# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.14](https://github.com/KarpelesLab/cverif/compare/v0.2.13...v0.2.14) - 2027-01-02

### Added

- *(progress)* log early runtime jobs on their workers ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(progress)* show how much of a worker’s job it spent waiting ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(verify)* apply and report budgets for selected source functions ([#312](https://github.com/KarpelesLab/cverif/pull/312))
- *(cli)* parse and document per-function search limits ([#312](https://github.com/KarpelesLab/cverif/pull/312))
- *(verify)* define per-function search budgets ([#312](https://github.com/KarpelesLab/cverif/pull/312))

### Fixed

- *(sat)* validate binary watches before using an implication or conflict ([#254](https://github.com/KarpelesLab/cverif/pull/254))
- *(verify)* retain ambiguous callers when selecting a private leaf
- *(verify)* execute linked 64-bit shift helpers with supplied source ([#314](https://github.com/KarpelesLab/cverif/pull/314))
- *(sat)* stop before moving a watch on a deleted long clause ([#254](https://github.com/KarpelesLab/cverif/pull/254))
- *(sat)* diagnose missing reasons before inspecting a cleared suffix ([#287](https://github.com/KarpelesLab/cverif/pull/287))
- *(inputs)* keep full Rust export names when selecting source budgets
- *(report)* preserve exact seconds in per-function limits ([#312](https://github.com/KarpelesLab/cverif/pull/312))
- *(verify)* try cuts covering every cycle of consecutive loops

### Performance

- *(verify)* skip unrelated symbol trials for closed direct calls
- *(verify)* free unused check slots when planning stops ([#267](https://github.com/KarpelesLab/cverif/pull/267))

### Testing

- *(verify)* check supplied shifts independently of their C definition
- *(progress)* check waiting time on the assigned runtime worker ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(verify)* check per-function time shares and full retries ([#312](https://github.com/KarpelesLab/cverif/pull/312))
- *(cli)* cover per-function search, cache reuse and selector errors ([#312](https://github.com/KarpelesLab/cverif/pull/312))

## [0.2.13](https://github.com/KarpelesLab/cverif/compare/v0.2.12...v0.2.13) - 2027-01-01

### Added

- *(progress)* log ambiguous symbol trials before function verification

### Documentation

- *(usage)* clarify how the planner shares workers under memory limits ([#267](https://github.com/KarpelesLab/cverif/pull/267))

### Fixed

- *(asm)* skip C suggestions for implicit register inputs
- *(c)* model an initial inline copy of a saved register as an entry input ([#310](https://github.com/KarpelesLab/cverif/pull/310))
- *(sat)* verify blockers of longer clauses at compaction ([#254](https://github.com/KarpelesLab/cverif/pull/254))
- *(sat)* check each decision level while backtracking ([#287](https://github.com/KarpelesLab/cverif/pull/287))
- *(verify)* reserve later queue time during early runtime checks ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(verify)* bound caller rechecks and log them alongside clone trials ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(c)* limit the large-copy bound to reads into private locals ([#308](https://github.com/KarpelesLab/cverif/pull/308))
- reuse read-only calls after swapping path-equal arguments
- *(c)* keep expired block locals out of later calls
- *(c)* preserve caller memory across polling and checking helpers
- *(c)* keep whole-object bounds for copies larger than an exposed local
- *(c)* apply visible array bounds before reading initializers
- *(c)* terminate token streams passed directly to parse_unit
- *(timing)* keep runtime checks in the phase that runs them ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(sat)* create replay directories and report recording failures

### Performance

- *(sat)* share repeated variable lists in diagnostic recordings (#254, #287)
- *(verify)* fill short initial queues before overlapping independent work ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(verify)* lend every worker a settled check forecast leaves free ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(verify)* keep coverage and diagnostics out of round forecasts ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(verify)* overlap rounds at available capacity and trim restart state ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(verify)* lend slots a small forecast leaves unused ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(verify)* share available memory slots between rounds and ordinary jobs ([#267](https://github.com/KarpelesLab/cverif/pull/267))

### Testing

- *(sat)* stream recordings and replay large traces with release checks (#254, #287)
- *(asm)* cover inline reads of the incoming r9 on Cortex-M0 and M3 ([#310](https://github.com/KarpelesLab/cverif/pull/310))
- *(progress)* cover clone trials and caller waits under a deadline ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(progress)* check ambiguous candidate trials before final verdicts ([#309](https://github.com/KarpelesLab/cverif/pull/309))
- *(data)* check zero-filled array tails with inherited bounds ([#303](https://github.com/KarpelesLab/cverif/pull/303))

## [0.2.12](https://github.com/KarpelesLab/cverif/compare/v0.2.11...v0.2.12) - 2027-01-01

### Added

- *(rust)* verify length queries directly on vec! and format! ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(progress)* report how many proofs the memory budget allows ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(rust)* verify the length of literal format! strings ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* accept named usize constants as vec! repeat counts ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* match predicates in competing macro expression arms ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(progress)* timestamp function and round events on one clock ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(c)* decide generic overflow built-in queries by compiler version

### Fixed

- *(progress)* atomically claim the ordinary start and done pair ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(sat)* reject retained levels inside a discarded trail segment ([#287](https://github.com/KarpelesLab/cverif/pull/287))
- *(verify)* keep ambiguous callback addresses independent of source order
- *(sym)* stop source loads at the deadline during long write-log scans ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(verify)* give pending checks the next available worker under memory pressure ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(verify)* use the workers that started to divide the run deadline ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(verify)* share run deadlines among the workers memory allows ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(sat)* release consumed proof steps at the same point in replay
- *(sat)* keep the triggering call and recordings after caught search panics
- *(rust)* name the Cargo crate needing a saved macro expansion ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(sat)* preserve earlier replay files when a process ID is reused
- *(rust)* resolve array lengths in crates importing GlobalAlloc ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(sat)* replay the independent checker with its original decision phase
- *(rust)* end macro expressions before forwarded types and paths ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(discover)* require a verified path before assigning a name
- *(verify)* resume queued work when running proofs release memory ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(verify)* follow shared Rust helper code before expanding the next call
- *(c)* defer comparison of private malloc stores during allocator trials
- *(c)* compare stores against the latest matching memset ([#295](https://github.com/KarpelesLab/cverif/pull/295))
- *(loops)* classify shared input terms in one traversal
- *(c)* track global field loads hoisted across a library copy ([#294](https://github.com/KarpelesLab/cverif/pull/294))

### Performance

- *(sym)* split merged comparisons on shared short-circuit operands ([#302](https://github.com/KarpelesLab/cverif/pull/302))
- *(verify)* finish small guarded loops and compare dividends before division
- *(verify)* overlap independent functions with rounds without --timeout ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(verify)* start independent checks in idle slots under --timeout ([#267](https://github.com/KarpelesLab/cverif/pull/267))

### Testing

- *(verify)* bound the work of halving a short in a four-iteration loop ([#302](https://github.com/KarpelesLab/cverif/pull/302))
- *(verify)* cover same-named local callback arguments in raw and ELF images ([#301](https://github.com/KarpelesLab/cverif/pull/301))
- *(c)* exercise a field load before memcpy with partial overlap ([#294](https://github.com/KarpelesLab/cverif/pull/294))

## [0.2.11](https://github.com/KarpelesLab/cverif/compare/v0.2.10...v0.2.11) - 2026-12-31

### Added

- *(rust)* verify short copied byte slices appended to VecDeque ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* follow linked byte deque extension helpers ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* follow concrete byte slice AsRef methods across Cargo crates ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* resolve qualified and renamed alloc::vec! initializers ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* match expression fragments by the macro definition edition ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* infer integer elements of local vec! initializers ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* accept borrowed tuple struct layouts for queue wrappers ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* check integer locals in elided Vec initializers ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* verify local literal Vec length after allocation elision ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* decode CStr arguments and constrain bytes at entry ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* check native CStr and optional CStr returns through the NUL ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* infer raw pointer casts from their expected pointee ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* verify CStr::from_ptr with a folded literal or a checked strlen ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* verify C string literals, raw delimiters and CStr pointers ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* resolve standard Result paths in conversions and patterns ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* bind concrete and caller-identified legacy impl methods ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* resolve qualified Option paths in generated enum conversions ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* preserve exact CStr errors across Result map payload changes ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* match erased generic symbols by disjoint source and object callers ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* verify trailing take and skip on mapped zip inputs ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* lend CStr views to inspect callbacks without exposing layout ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* bind opaque static addresses to checked C definitions in either input order ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* verify exact CStr terminators and match interior NUL positions ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* verify mapped inputs at both levels of a nested zip ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* coerce thin references to matching raw pointers ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* import concrete repr(C) array wrappers from Cargo dependencies ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* check borrowed fieldless enums against a supplied tag layout ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* decode UTF-8 scalars for character predicates and report validity assumptions ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* short-circuit string character predicates one scalar at a time ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* verify byte-bounded CStr conversion and linked UTF-8 checks ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* follow linked Chars::next through the standard iterator impl ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* destructure nested zip pairs in iterator callbacks ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* verify VecDeque truncation and follow its outlined helper ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* preserve literal types and UTF-8 bytes for generic AsRef calls ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* check borrowed constant aliases and UTF-8 byte views in static data ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* evaluate bounded byte literal lookups in constant expressions
- *(rust)* verify borrowed byte arrays, slices and strings from literal constants
- *(rust)* bind a nested pair in a zipped for loop ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* resolve absolute Default paths in expanded implementations ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* verify VecDeque pushes into spare capacity
- *(rust)* verify unit results with a character and index error ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* specialize generic functions in their defining Cargo crate ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* read saved expansions with Rust 2015 and older prelude forms ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* validate UTF-8 one scalar at a time for variable-length slices ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* match casts in competing expression macro arms ([#264](https://github.com/KarpelesLab/cverif/pull/264))

### Documentation

- *(rust)* explain lookups for imported byte slice conversions ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* describe qualified and renamed vector macros ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* show numbered layout fields and clarify macro edition limits ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- describe qualified Option paths, mapped C string errors and typed alignment
- *(rust)* describe borrowed CStr callbacks and invalidate old results ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* describe exact C string validation and nested zip callbacks ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* explain truncation and mixed-profile overflow checks ([#264](https://github.com/KarpelesLab/cverif/pull/264))

### Fixed

- *(rust)* follow the byte deque write_iter helper used by BitBox ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(mem)* leave room below the stop threshold when admitting parallel proofs
- *(c)* retry private statics across hosted free under its library contract
- *(c)* track -fno-builtin-free independently of allocator alignment ([#293](https://github.com/KarpelesLab/cverif/pull/293))
- *(cache)* invalidate results before Rust ownership and macro edition fixes
- *(rust)* keep block and closure results separate from their source places
- *(rust)* account for nested moves in unused closures
- *(sym)* keep alias checks for duplicated input bytes
- *(cache)* invalidate results predating Rust capture and Vec checks
- *(timing)* separate function work from library routines ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(rust)* account for guard moves hidden by raw names and formatting
- *(rust)* check implicit captures of local Vec values in unused closures ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* refuse ownership transfer of a length-only Vec into a closure ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* follow linked rustc allocation shim instructions ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* recognize storage-free unit struct statics ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(term)* recognize remainders after a wrapping increment
- *(sym)* keep disjointness checks for byte copies
- *(sat)* refuse mutations before preparing a focused call after unwind ([#254](https://github.com/KarpelesLab/cverif/pull/254))
- *(sat)* identify missing propagation reasons in state reports ([#287](https://github.com/KarpelesLab/cverif/pull/287))
- *(sym)* preserve overlap choices across packed byte stores
- *(rust)* record the CStr pointer contract at the unsafe call ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* preserve raw extern crate identifiers during path resolution ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* reserve literal function exports before matching Rust symbols
- *(rust)* check ambiguous parents inside escaped legacy impl paths
- *(cache)* invalidate results after address formation and Rust path corrections
- *(rust)* require module bindings for explicit library variant and FFI paths ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(c)* keep address formation separate from pointer accesses
- *(rust)* reject legacy symbols beneath ambiguous value and type paths ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(c)* reject known misalignment on the path of a typed access
- *(rust)* follow legacy closure and Ready poll code in Thumb executors ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* identify legacy Future poll methods on local records ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* bind complete legacy method symbols and guard erased trait defaults ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* preserve whole CStr views through eager Result fallbacks ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* follow linked core byte search helpers in CStr scans ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* resolve shared methods with unrelated imports in scope ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* verify local Cargo specializations through all direct callers ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- exclude null and wrapping string literal addresses from image matching ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* preserve AsRef and borrowed range types through generic calls ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* bound VecDeque capacity reads and the length at push ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* resolve re-exported standard trait impls across Cargo dependencies ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* keep prelude re-exports and raw trait paths in method lookup ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* follow outlined StepBy calls and nested iterator nth helpers ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* bind outlined Cargo generics to their instantiating crates
- *(rust)* follow linked Range::nth through the iterator implementation module ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* keep address comparisons of folded literals undecided when storage may overlap
- *(rust)* compare both byte extents of exclusive numeric array arguments ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* distinguish generic arguments with identical paths from different crates ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* keep shared module specializations in their own crate root ([#264](https://github.com/KarpelesLab/cverif/pull/264))

### Other

- Resolve CStr::as_ptr callbacks with inferred null defaults ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Show the number of unproved functions in the CLI verdict
- Return the inserted VecDeque slot for mutable Rust pushes

### Performance

- *(progress)* estimate check durations only for logged rounds ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(c)* store common dependencies once per preprocessed token run
- *(c)* index named object ranges during literal placement
- *(ct)* index nonreturning declarations and possible address aliases ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(c)* share the unique code binding index for literals and split objects
- *(c)* index candidate string terminators during literal placement
- *(c)* reuse incoming edges for caller eligibility
- *(c)* skip retokenizing unchanged, fully guarded headers
- *(ct)* share immutable program metadata across checks and rounds ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(c)* index exact addresses for declared functions during environment setup
- *(image)* infer missing symbol sizes by walking distinct addresses once
- *(verify)* index function aliases and exported addresses during setup
- *(verify)* index clone symbols and definitions when scheduling large builds ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(cache)* hash the running executable once in bounded blocks
- *(verify)* explore guarded Rust scans before guessing loop relations ([#264](https://github.com/KarpelesLab/cverif/pull/264))

### Testing

- *(rust)* normalize CStr fixture line endings before mutation on Windows
- *(mem)* admit all four workers before simulating pressure
- *(sat)* exercise deep focused backtracking and watch movement across interruptions
- *(rust)* catch signalling NaN differences in rustc 1.95 Cortex-M7 code

## [0.2.10](https://github.com/KarpelesLab/cverif/compare/v0.2.9...v0.2.10) - 2026-12-30

### Added

- *(rust)* select an expanded Cargo library or binary by original crate root ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* check mutable UTF-8 views and writes to the original input ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* check immediate aborts and preserve inlined slice lengths ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* capture and forward ordinary item fragments in declarative macros ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(inputs)* check raw callback pointers without assigning function extents
- *(rust)* verify Result<u8, E> with a character and index error
- *(library)* contracts for fabs, fmax, fmin and their float and long double forms, as C11 gives them ([#275](https://github.com/KarpelesLab/cverif/pull/275))
- *(rust)* compile_error! under a condition that is not decided is left out ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* a feature gate of rustdoc at the head of a crate is read ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* into_iter() on an array is read by the edition ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* the edition of a crate says where the path of an import starts ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* a destructor of a type that is not modelled stops no other function ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* a macro that stays may write built-in attributes ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* a cfg_attr under an unknown condition is read where nothing is read from its attributes ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* a refusal for a macro says where the macro is from ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* a module file under an unknown condition is read where it adds nothing ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* an import of the standard Drop is the trait, and Drop as a bound makes no destructor ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* naming core again leaves it the standard library ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* a type or a path is captured in a macro arm that a later arm could replace ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* inert attributes on an item macro invocation no longer stop the crate ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(verify)* a function that differs says when the difference lies outside the calls of the C sources ([#259](https://github.com/KarpelesLab/cverif/pull/259))
- *(progress)* each check of constant time has its two lines in the log ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(rust)* should_panic and ignore no longer stop the crate ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* diagnostic:: attributes leave the item as it is written ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* local_inner_macros and rustfmt::skip on a macro definition are read ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* include! in item position reads the file it names ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* a module that re-exports core with a glob is read ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* a macro can capture a visibility with $v:vis ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* #[macro_use] extern crate alloc is read, anywhere at the crate root ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* a static marked #[global_allocator] no longer stops its crate ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(c)* the cleanup attribute of a variable is modelled ([#263](https://github.com/KarpelesLab/cverif/pull/263))

### Documentation

- what is assumed of an access a constant offset from a pointer, and from which paragraphs ([#279](https://github.com/KarpelesLab/cverif/pull/279))
- what a run does when a thread nearly uses up its stack ([#273](https://github.com/KarpelesLab/cverif/pull/273))
- how the words of a table of addresses are counted, and what a symbol file's mapping symbols do ([#274](https://github.com/KarpelesLab/cverif/pull/274))
- *(ct)* why a marked function fitted to its callers keeps its claim open ([#270](https://github.com/KarpelesLab/cverif/pull/270))
- *(rust)* what else the edition changes ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- a unit read with `long` as `int` is verified, and a difference in it is not sure ([#268](https://github.com/KarpelesLab/cverif/pull/268))
- *(sym)* Event::keeps_world is also set for a function of the program
- *(ct)* internal functions the compiler fitted to their callers ([#270](https://github.com/KarpelesLab/cverif/pull/270))
- external functions compiled for their callers ([#259](https://github.com/KarpelesLab/cverif/pull/259))
- *(c)* the orders tried for a side effect and a read that are not sequenced ([#269](https://github.com/KarpelesLab/cverif/pull/269))
- *(ct)* the rounds of checks, what the progress log says of them, and how to size --timeout ([#267](https://github.com/KarpelesLab/cverif/pull/267))

### Fixed

- *(sat)* verify the level of each marked literal before resolution ([#287](https://github.com/KarpelesLab/cverif/pull/287))
- *(verify)* run later jobs outside the result lock ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(rust)* validate crate_name before assigning a Cargo instance label ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(exec)* account for pointer offsets in bit-fields and structure copies
- *(sat)* save invalid watch replays before unwinding and check binary blockers ([#254](https://github.com/KarpelesLab/cverif/pull/254))
- *(sat)* stop at an inconsistent trail cut or conflict level ([#287](https://github.com/KarpelesLab/cverif/pull/287))
- *(verify)* retain divisions from both sides of merged branches
- *(rust)* check integer TryFrom and TryInto before unwrap and expect ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* preserve method lookup across block-local projection helpers
- *(rust)* recapture forwarded literal expressions in competing macro arms ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* distinguish local enum glob imports from block macro imports ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* read a public const or static through its terminating semicolon ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* recognize a second import of the same standard allocation macro ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* walk expression groups independently of macro recursion ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* distinguish optional bounds from duplicate macro captures ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* reserve associated types hidden in anonymous constants
- *(rust)* expand recursive item macros on an explicit stack
- *(rust)* read impls grouped by an anonymous constant and local marker assertions
- *(memory)* watch running proofs against an 8 GiB process limit by default
- *(rust)* select and expand associated items in unsafe traits and impls ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* match bound lists and joined generic closings in macro arms ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* call, bind and pass closures captured by macro expressions ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(fp)* the evaluator of a contract's check needs no mutable binding ([#275](https://github.com/KarpelesLab/cverif/pull/275))
- *(c)* a statement expression that ends in a bit-field has the type its compiler gives it ([#268](https://github.com/KarpelesLab/cverif/pull/268))
- *(c)* a type that is asked is compared as declared, a bit-field has the type of its width ([#268](https://github.com/KarpelesLab/cverif/pull/268))
- *(c)* a built-in has the result type of its prototype ([#268](https://github.com/KarpelesLab/cverif/pull/268))
- *(c)* a constant has the type its suffix, form and prefix give it ([#268](https://github.com/KarpelesLab/cverif/pull/268))
- *(rust)* a glob over a dependency admits a name that leads to an item of the standard library ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* an import takes a call of an array's method only where it may have a method of the name ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* a macro of the library by its path is known in a module that an attribute leaves out ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* the import of a dependency's variant under a name of the prelude is read where the variant is a value ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* an import that leads out of the crate may bring a trait that is found before the type's own method ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* a method of a trait that is found before the type's own is not read as the type's own ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* a Rust function is run in Rust's order only, and nothing is assumed of two of its stores ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(exec)* the address of an element is no access to the element
- *(exec)* an element of a flexible array member that an initializer gives is inside its object
- *(exec)* a pointer and what a constant offset reaches from it are in one object ([#279](https://github.com/KarpelesLab/cverif/pull/279))
- *(bindiff)* a call of an external function is not one of the static function of its name that does not return
- *(c)* an attribute after a declarator is that declarator's alone
- *(c)* the value of an earlier call is taken for a call of the same function only
- *(ct)* the constant-time marks are the marked function's, not its name's
- *(ct)* Spec::new names the code that does not return where no function of the name returns
- *(ct)* a branch into a call is a stop only where the function called does not return
- *(verify)* a body too deep to be written out is grouped with no other ([#273](https://github.com/KarpelesLab/cverif/pull/273))
- *(verify)* a worker that nearly uses up its stack gives its function up ([#273](https://github.com/KarpelesLab/cverif/pull/273))
- *(c)* source nested deeper than the stack of its reader is an error ([#273](https://github.com/KarpelesLab/cverif/pull/273))
- *(cache)* a result stored before the words of a table were counted from the path is not reused ([#274](https://github.com/KarpelesLab/cverif/pull/274))
- *(thumb)* the entries of a table of addresses are counted from what the path says of the index ([#274](https://github.com/KarpelesLab/cverif/pull/274))
- *(verify)* the frame a followed function releases before its last call is its own ([#272](https://github.com/KarpelesLab/cverif/pull/272))
- *(image)* an absolute symbol typed as an object is kept ([#272](https://github.com/KarpelesLab/cverif/pull/272))
- *(ct)* no round waits for a check made ahead whose thread failed ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(ct)* a check made ahead goes first when memory runs short ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(ct)* a function marked constant time never ends without a result and a claim ([#270](https://github.com/KarpelesLab/cverif/pull/270))
- *(c)* a bit-field is read before or after the other operand of its compound assignment
- *(c)* two side effects of two operands on one scalar object are undefined
- *(c)* two lvalues of scalar types of one size are one object only where their types are one
- *(c)* that a function does not return is a fact of that function, not of its name
- *(rust)* an import does not bring what its module hides under the same name ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* a method of the prelude that takes the receiver as it is comes first ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* a temporary of a block's last expression is dropped where the edition says ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* a macro's tokens keep the edition of the crate that wrote them ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(c)* two stores of an assignment that only share bytes are made in either order
- *(c)* two pointers subtracted are less than PTRDIFF_MAX bytes apart
- *(c)* a fact read through a callee is one of the function its call is read as
- *(rust)* a name that a glob gives beside one of another kind is not lost ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(verify)* a unit read with `long` as `int` for want of another unit's compiler is verified ([#268](https://github.com/KarpelesLab/cverif/pull/268))
- *(c)* __builtin_expect and __builtin_assume_aligned have the type of their prototype ([#268](https://github.com/KarpelesLab/cverif/pull/268))
- *(c)* the type of a conditional expression of two pointers is not taken for granted ([#268](https://github.com/KarpelesLab/cverif/pull/268))
- *(verify)* a pure library call the binary leaves out is passed before an assembly statement too ([#265](https://github.com/KarpelesLab/cverif/pull/265))
- *(c)* _Generic and __builtin_types_compatible_p do not tell `int` from `long` where `long` is read as `int` ([#268](https://github.com/KarpelesLab/cverif/pull/268))
- *(c)* a unit without a record does not make the others' types a misreading ([#268](https://github.com/KarpelesLab/cverif/pull/268))
- *(rust)* a module under an unknown condition stops the crate unless it adds no item ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* a macro re-exported through a dependency of a dependency is known ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* a macro left in a block stops the crate unless it adds no item ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* a destructor written r#drop is not left out ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* an impl inside a block stops the crate ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* an import from a child module that globs its parent is no cycle ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* braces of a const argument in an item header are no item body ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(c)* a null pointer passed to the built-in memset, memcpy or memmove leaves the path undefined
- *(c)* a function GCC builds without strict aliasing is held to no type-based rule
- *(verify)* the walks over a function's code go on past an instruction of an IT block
- *(c)* a callee that calls the program's own memset is not known to store nothing
- *(ct)* a function the compiler fitted to its callers is checked with them, not alone ([#270](https://github.com/KarpelesLab/cverif/pull/270))
- *(ct)* a check stopped ahead of its round leaves the tables of the run as the code says ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(c)* the orders added for C are not tried in a Rust function ([#269](https://github.com/KarpelesLab/cverif/pull/269))
- *(c)* with a comma operator in an operand, the other operand may come between its two parts ([#269](https://github.com/KarpelesLab/cverif/pull/269))
- *(c)* a side effect and a read that C leaves unsequenced are compared in either order ([#269](https://github.com/KarpelesLab/cverif/pull/269))
- *(c)* a difference that only the alignment of malloc's result explains is inconclusive, not a mismatch ([#261](https://github.com/KarpelesLab/cverif/pull/261))
- *(rust)* a keyword before ! and a group is no macro invocation ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* a type, a path and an expression given to a macro end where rustc ends them ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(verify)* a pointer to an object that was not located is compared with no address ([#260](https://github.com/KarpelesLab/cverif/pull/260))
- *(c)* the statics of -flto units are placed by what the image says of them ([#260](https://github.com/KarpelesLab/cverif/pull/260))
- *(alias)* code of a unit with unknown options counts after it has run, not only while it runs
- *(options)* saving and restoring the options gives no function options of its own ([#262](https://github.com/KarpelesLab/cverif/pull/262))
- *(callers)* a static function that assembly names, or that has another name, is not fitted to its callers
- *(callers)* a function that was not read takes the fitting from the statics it names, not from its whole unit ([#262](https://github.com/KarpelesLab/cverif/pull/262))
- *(alias)* a unit built with strict aliasing keeps its rule beside Rust code and units built without ([#258](https://github.com/KarpelesLab/cverif/pull/258))
- *(c)* a call that stores only in locals of its caller leaves the rest of memory as it was ([#266](https://github.com/KarpelesLab/cverif/pull/266))

### Other

- Keep linked routine checks when a library call folds away ([#275](https://github.com/KarpelesLab/cverif/pull/275))
- Preserve every linked math dependency from C11 retries
- Keep opaque handle mutation checks effective on CRLF checkouts
- Defer quadratic comparisons between memory reads on long paths
- Validate bounded Rust byte slices for core::str::from_utf8
- Check saved rustc expansions for individual Cargo crates ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Respect cfg on forwarded Rust macro statements in nested blocks
- Distinguish completed retries from out-of-memory failures in CLI reports
- Keep definitely overlapping freestanding memcpy calls in the event stream
- Check cached explanations with recorded and unknown overflow settings ([#278](https://github.com/KarpelesLab/cverif/pull/278))
- Exercise deferred C macro rescanning against GCC and Clang
- Track re-exported derive names without executing procedural macros ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Resolve local Rust modules named like Cargo dependencies and bool ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Preserve literal spellings through C macro substitution and stringizing
- Check CMSIS PSP writes under explicit privileged MSP entry ([#288](https://github.com/KarpelesLab/cverif/pull/288))
- Report conditional coverage separately when following a callee leaves a bounded retry
- Borrow single elements as Rust slices and preserve unchecked UTF-8 views
- Bound UTF-8 character boundary scans on borrowed Rust strings ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Check Rust word copies by source and destination alignment ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Follow and check outlined Rust VecDeque methods in linked code ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Keep whole record and array copies within the address space ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Keep optional array fixture changes independent of checkout line endings
- Check copied Rust Option byte arrays and explicit native layouts ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Match closures and generic calls in competing Rust macro arms ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Call direct Rust functions and methods lazily in Option::and_then ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Verify borrowed VecDeque access, mutation and pops with explicit buffer offsets ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Cover nullable queue handles through checked length conversion ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Borrow Rust records through immediate opaque handle casts with a supplied layout ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Track local TryFrom and TryInto names when resolving conversion traits ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Check borrowed VecDeque lengths and clearing with explicit compiler offsets ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Infer Rust NonNull::as_ptr pointees from raw pointer context ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Follow concrete AsRef and AsMut slice conversions and reject unresolved alternatives ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Find Rust macros through public crate and module re-exports ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Validate borrowed Rust struct layouts against their defining Cargo targets ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Carry opaque repr(C) handles across Cargo imports for raw pointers ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Read absolute standard derives and name unexpanded Rust derives in diagnostics ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Explain why an inlined Rust callee could not be read ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Resolve Rust macro calls via block imports and re-exported crates in BitBox02 ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Scope Rust block imports to each associated item during macro checks ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Distinguish local Rust type aliases from derive macros in glob imports ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Resolve original Rust imports by their crate edition in mixed builds ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Read qualified expression paths in competing Rust macro arms and locate item errors ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Document Rust module and value imports, anonymous preludes and test builds
- Match Rust path calls in competing expression macro arms
- Keep built-in Rust derives visible beside an imported local trait ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Read expect lint attributes on Rust enum variants and their globs
- Carry anonymous trait imports through Rust globs with their visibility
- Match Rust macro argument doc comments as attributes
- Match Rust expression operands and forwarded fields in competing macro arms ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Keep test-only rejection coverage with a nested external Rust macro ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Leave Rust test functions out of known non-test builds before expanding their bodies
- Expand Rust function-local macros and check their nested calls ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Resolve a Rust module beside an imported function of the same name
- Resolve Rust globs of macro-generated modules after expansion ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- End a repeated macro expression before the type following a literal
- Resolve Rust hint globs and check Cortex-M spin hints against YIELD ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Document item captures and schedule their compiler regressions ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Resolve standard Rust primitive modules through named and glob imports ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Schedule callback initializer regressions with the ambiguous symbol tests
- Check that passing an optional unit guard stays unsupported ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Exclude unresolved callback words from read-only constant coverage
- Keep unit guards with Drop out of the inert unit representation ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Carry plain repr(C) record layouts across direct Cargo dependencies
- Follow Rust macro re-exports from absolute Cargo paths ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Document Rust macro fragment boundaries and closure calls
- Schedule the new Rust Result layout regressions in CI
- Resolve standard Rust FFI scalar aliases on Thumb
- Distinguish method-local Drop guards from the enclosing trait impl ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Select Rust function statements before expanding disabled macros ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- Model Rust repr(C) opaque queue handles as zero-sized pointer targets
- Record the macro closure tests for CI sharding
- Keep compiler enum rules in every preprocessor reading
- Provide a fallback for direct includes of strings.h
- keep guard_absolute's corpus as on master until its tests follow ([#272](https://github.com/KarpelesLab/cverif/pull/272))
- *(docs)* the same-object rule for subscripts, unfinished ([#279](https://github.com/KarpelesLab/cverif/pull/279))
- *(test)* guard_absolute independent of the compiler's version, unfinished ([#272](https://github.com/KarpelesLab/cverif/pull/272))
- *(explain)* a MISMATCH carries its explanation, unfinished and not gated ([#278](https://github.com/KarpelesLab/cverif/pull/278))
- *(c)* macro rescanning as C11 6.10.3.4 gives it, unfinished and not gated ([#276](https://github.com/KarpelesLab/cverif/pull/276))
- *(fp)* contracts for fabs/fmax/fmin, unfinished and not gated ([#275](https://github.com/KarpelesLab/cverif/pull/275))
- *(c)* offer the other order of unsequenced stores where no load since meets them, not gated ([#268](https://github.com/KarpelesLab/cverif/pull/268))

### Performance

- *(rust)* share imported macro tokens across expansions in a file ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(c)* share the reading plan and type index across program rewrites
- *(verify)* bound write logs copied while sampling joins
- *(verify)* skip rebuilding alternative programs past the run deadline
- *(c)* reuse frequent numeric and identifier spellings within large source files
- *(c)* index assembly references and defined functions for firmware images
- *(c)* share alternative declarations across all names they define
- *(c)* borrow shared tokens when comparing alternative source readings
- *(verify)* try merging long chains of conditional updates before splitting
- *(c)* index local statics and symbol components for large firmware images
- *(verify)* share immutable image bytes and their index across proof workers
- *(verify)* skip unrelated symbol trials for selected independent leaves
- *(ct)* a check made ahead is not made a second time where the clock cut it or the run had it ([#267](https://github.com/KarpelesLab/cverif/pull/267))
- *(ct)* a check of constant time is not made twice, and is made ahead of its round ([#267](https://github.com/KarpelesLab/cverif/pull/267))

### Testing

- *(sat)* exercise invalid watch replay with optional state checks enabled ([#254](https://github.com/KarpelesLab/cverif/pull/254))
- *(e2e)* a function computing with a bit-field of 33 to 63 bits is refused on GCC's units ([#268](https://github.com/KarpelesLab/cverif/pull/268))
- the unfinished tests of #275, #276 and #278 are ignored until their work is done
- *(c)* the type of a constant, a built-in, a qualified type, a bit-field and a string ([#268](https://github.com/KarpelesLab/cverif/pull/268))
- *(rust)* a function of an imported trait that takes no receiver takes no call of the library's ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(exec)* each side of every boundary of an object, for an access a constant offset from a pointer ([#279](https://github.com/KarpelesLab/cverif/pull/279))
- *(rust)* a marked naked function has a claim that establishes nothing ([#270](https://github.com/KarpelesLab/cverif/pull/270))
- *(verify)* functions and sources too deep for the stack of their thread ([#273](https://github.com/KarpelesLab/cverif/pull/273))
- *(thumb)* a raw image's table of addresses has the bytes proved that the ELF file has ([#274](https://github.com/KarpelesLab/cverif/pull/274))
- *(c)* a path in the report's reading line is looked for in the JSON report as that writes it ([#268](https://github.com/KarpelesLab/cverif/pull/268))
- *(rust)* what an import from a dependency does not bring ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(c)* what `long` read as `int` does not answer is refused in a verified unit too ([#268](https://github.com/KarpelesLab/cverif/pull/268))
- *(rust)* the fixtures of the skipped crates are read with the repository's line ends
- *(rust)* a glob in a block is not trusted for the names only std has ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(rust)* a macro exported from a block is the macro of the crate root ([#264](https://github.com/KarpelesLab/cverif/pull/264))
- *(ct)* constant time under a calling interface the compiler changed ([#270](https://github.com/KarpelesLab/cverif/pull/270))
- *(lto)* an external function compiled for its callers stays a MISMATCH and says where the difference lies ([#259](https://github.com/KarpelesLab/cverif/pull/259))
- *(c)* the unsequenced read and store of the issue in a loop ([#269](https://github.com/KarpelesLab/cverif/pull/269))

## [0.2.9](https://github.com/KarpelesLab/cverif/compare/v0.2.8...v0.2.9) - 2026-12-28

### Added

- *(progress)* the log says what each function held, and what holds the memory of a run short of it ([#256](https://github.com/KarpelesLab/cverif/pull/256))
- *(verify)* a call passes a file-scope register variable on to the function that reads it ([#249](https://github.com/KarpelesLab/cverif/pull/249))

### Fixed

- *(mem)* the watch of a memory limit does not wait for a function that does not answer ([#256](https://github.com/KarpelesLab/cverif/pull/256))
- *(mem)* a function asked to give its memory up looks in the solver too, not only as it builds a term ([#256](https://github.com/KarpelesLab/cverif/pull/256))
- *(thumb)* an UNPREDICTABLE transfer of several registers in the binary is no instruction
- *(asm)* a statement that may fall through or come back is not the end of the path ([#253](https://github.com/KarpelesLab/cverif/pull/253))
- *(asm)* a statement that clobbers lr may load it, and ldm/stm are what GNU as makes of them ([#253](https://github.com/KarpelesLab/cverif/pull/253))
- *(asm)* a number is read as GNU as reads it, with its C suffix ([#255](https://github.com/KarpelesLab/cverif/pull/255))
- *(asm)* a literal load of a 16-bit value is the movw GNU as makes of it
- *(sat)* watches are checked at every compaction, and a solver that unwound is not used again ([#254](https://github.com/KarpelesLab/cverif/pull/254))
- *(report)* a function whose verification ends in an internal error or is given up keeps its size ([#254](https://github.com/KarpelesLab/cverif/pull/254))
- *(verify)* a local is placed from a record a later store may have overwritten ([#257](https://github.com/KarpelesLab/cverif/pull/257))
- *(c)* a call that passes fewer arguments than the function is defined with is not verified ([#251](https://github.com/KarpelesLab/cverif/pull/251))
- *(report)* a function nothing reached is listed whatever else has its name ([#252](https://github.com/KarpelesLab/cverif/pull/252))
- *(report)* the reading of the source names where it is from, not the image's records for every one ([#250](https://github.com/KarpelesLab/cverif/pull/250))
- *(verify)* a routine of the image is read as the program is, and names no guess of the build ([#248](https://github.com/KarpelesLab/cverif/pull/248))
- *(verify)* a pointer word whose function is not settled is not credited by the order of the sources ([#247](https://github.com/KarpelesLab/cverif/pull/247))
- *(asm)* say what an inline instruction does that is not modelled, not that one target lacks its encoding ([#246](https://github.com/KarpelesLab/cverif/pull/246))
- *(verify)* a wait for another thread's divider proof ends when its time has come, not before
- *(verify)* read a hosted program's call of its own strcmp or strchr as a call of that function first ([#242](https://github.com/KarpelesLab/cverif/pull/242))

## [0.2.8](https://github.com/KarpelesLab/cverif/compare/v0.2.7...v0.2.8) - 2026-12-26

### Documentation

- strcat of a literal is compared with strlen and the stores at its end ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- what the cases of an object's weak symbols cost, and what the cache shares ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- weak definitions of a relocatable object ([#242](https://github.com/KarpelesLab/cverif/pull/242))
- what a comparison of two addresses the image does not give is worth ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- unrolled loops on branches of their own, each by its own variable ([#239](https://github.com/KarpelesLab/cverif/pull/239))
- *(progress)* which results the progress log has lines for, and when ([#237](https://github.com/KarpelesLab/cverif/pull/237))
- *(ct)* what a run that --timeout cut says of the functions below a check not made ([#237](https://github.com/KarpelesLab/cverif/pull/237))
- strcat to a known string is compared with strcpy to its end ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- the length taken again after an append is the first one plus what was appended ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- indeterminate bytes of a local stay so across a call that does not write them ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- strnlen is computed from the bytes stored before it ([#238](https://github.com/KarpelesLab/cverif/pull/238))

### Fixed

- *(verify)* a built-in's call by a weak symbol of an object file is no proof before the link ([#242](https://github.com/KarpelesLab/cverif/pull/242))
- *(verify)* verify a build that does not say whether it is hosted under both readings ([#242](https://github.com/KarpelesLab/cverif/pull/242))
- *(c)* a null pointer is no argument of a hosted program's library function ([#242](https://github.com/KarpelesLab/cverif/pull/242))
- *(verify)* find the pure callee by the code a call reaches, not by its name ([#242](https://github.com/KarpelesLab/cverif/pull/242))
- *(c)* give memchr's null result its meaning for a short constant length ([#242](https://github.com/KarpelesLab/cverif/pull/242))
- *(c)* a compiler built-in is the library's function in a freestanding program too ([#242](https://github.com/KarpelesLab/cverif/pull/242))
- *(c)* read strcat of a literal as the reading of its destination and its stores ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- *(verify)* a call by a weak symbol of an object file is a call the link decides ([#242](https://github.com/KarpelesLab/cverif/pull/242))
- *(c)* compare the addresses of two objects the image does not place as C does ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- *(image)* count the undefined weak symbols something depends on ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- *(verify)* find each unrolled loop's first round by its own variable ([#239](https://github.com/KarpelesLab/cverif/pull/239))
- *(ct)* the JSON names every callee not checked below a violation too ([#237](https://github.com/KarpelesLab/cverif/pull/237))
- *(progress)* a routine of an assembly file has its lines in the log ([#237](https://github.com/KarpelesLab/cverif/pull/237))
- *(progress)* every result the checks of callees settle has its lines in the log ([#237](https://github.com/KarpelesLab/cverif/pull/237))
- *(ct)* a function that was not checked names every function it may give secrets ([#237](https://github.com/KarpelesLab/cverif/pull/237))
- *(ct)* a check that --timeout left unmade leaves no claim on what it may call ([#237](https://github.com/KarpelesLab/cverif/pull/237))
- *(ct)* a caller of an established violation is one wherever the rounds are cut ([#237](https://github.com/KarpelesLab/cverif/pull/237))
- *(c)* read the sources where no thread can be started for it ([#241](https://github.com/KarpelesLab/cverif/pull/241))
- *(c)* compare strcpy to the end of a known string with the source's strcat ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- *(c)* give strlen the earlier length plus what the path appended since ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- *(c)* leave a local's indeterminate bytes as they are across a call that does not write them ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- *(c)* give strnlen its result over the bytes the path stored ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- *(c)* a call followed into the program's own memcmp rests on that function alone ([#242](https://github.com/KarpelesLab/cverif/pull/242))

### Performance

- *(cache)* keep what a definition is under a built-in's other name ([#242](https://github.com/KarpelesLab/cverif/pull/242))
- *(cache)* verify a function once for the links that differ in nothing of it ([#238](https://github.com/KarpelesLab/cverif/pull/238))

### Testing

- *(c)* ask what the compilers did only where one was there to build ([#242](https://github.com/KarpelesLab/cverif/pull/242))
- *(c)* tell the tests of an appended literal which build their fixture is ([#242](https://github.com/KarpelesLab/cverif/pull/242))
- *(c)* strcat of a literal made strlen and the stores at the end it found ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- *(ct)* cut a named check after a number of paths, and a check cut again ([#237](https://github.com/KarpelesLab/cverif/pull/237))
- *(c)* strcat to a string the function stored, made strcpy to its end ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- *(c)* the length taken again after the function appended to the string ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- *(c)* a computed length of a local array whose rest is never stored ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- *(c)* bounded lengths the compiler computes from the stores before strnlen ([#238](https://github.com/KarpelesLab/cverif/pull/238))

## [0.2.7](https://github.com/KarpelesLab/cverif/compare/v0.2.6...v0.2.7) - 2026-12-23

### Added

- *(verify)* name the worker thread in the progress log ([#236](https://github.com/KarpelesLab/cverif/pull/236))

### Documentation

- *(output)* a function is given up for an allocation that has no memory ([#241](https://github.com/KarpelesLab/cverif/pull/241))
- an ordinary call of the program's memcmp, strcmp, strcpy or strchr ([#242](https://github.com/KarpelesLab/cverif/pull/242))
- a function reached under a built-in's name by an alias ([#242](https://github.com/KarpelesLab/cverif/pull/242))
- the reference routines of memcmp, strcmp, strcpy and strchr ([#242](https://github.com/KarpelesLab/cverif/pull/242))
- an unrolled loop that runs its remainder first after another loop ([#239](https://github.com/KarpelesLab/cverif/pull/239))
- how far the bytes before strlen are followed ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- lengths known from the bytes stored before strlen ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- memory mappings, and the allocator of the musl build ([#241](https://github.com/KarpelesLab/cverif/pull/241))
- explicit built-ins are the library's functions ([#242](https://github.com/KarpelesLab/cverif/pull/242))
- the time limit counts a function's own work ([#237](https://github.com/KarpelesLab/cverif/pull/237))

### Fixed

- *(verify)* go on with the worker threads that could be started ([#241](https://github.com/KarpelesLab/cverif/pull/241))
- *(mem)* give up the function that holds the most, also when it waits for memory ([#241](https://github.com/KarpelesLab/cverif/pull/241))
- *(bindiff)* compare object files in every link and in both placements ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- *(image)* verify an object file for each way the link may leave its weak symbols ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- *(c)* read a hosted program's call of its own memcmp, strcmp, strcpy and strchr as the library's ([#242](https://github.com/KarpelesLab/cverif/pull/242))
- *(verify)* try a function reached under a built-in's name as that built-in ([#242](https://github.com/KarpelesLab/cverif/pull/242))
- *(verify)* compare a program's memcmp, strcmp, strcpy and strchr with reference routines ([#242](https://github.com/KarpelesLab/cverif/pull/242))
- *(ct)* a check the clock cut keeps its result where it is not made again ([#237](https://github.com/KarpelesLab/cverif/pull/237))
- *(ct)* make the checks the first part left unfinished after the others ([#237](https://github.com/KarpelesLab/cverif/pull/237))
- *(ct)* keep what the checks made after the other functions found when cut ([#237](https://github.com/KarpelesLab/cverif/pull/237))
- *(verify)* prove three unrolled fills chosen by a switch ([#239](https://github.com/KarpelesLab/cverif/pull/239))
- *(verify)* prove unrolled loops from the short path under a small work limit ([#239](https://github.com/KarpelesLab/cverif/pull/239))
- *(verify)* prove two unrolled fills one after the other ([#239](https://github.com/KarpelesLab/cverif/pull/239))
- *(verify)* prove two unrolled fills as gcc builds them ([#239](https://github.com/KarpelesLab/cverif/pull/239))
- *(verify)* list the ranges of the binary coverage in the order of their addresses ([#240](https://github.com/KarpelesLab/cverif/pull/240))
- *(verify)* put an object's initial value together across recorded cuts only ([#240](https://github.com/KarpelesLab/cverif/pull/240))
- *(c)* give strlen its length over the bytes the path stored ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- *(mem)* set the reserve aside in the heap when the system has no room ([#241](https://github.com/KarpelesLab/cverif/pull/241))
- *(mem)* give back to the system only ranges of whole pages ([#241](https://github.com/KarpelesLab/cverif/pull/241))
- *(mem)* say when memory mappings, not memory, ran out ([#241](https://github.com/KarpelesLab/cverif/pull/241))
- *(mem)* serve the musl build's blocks from a heap of its own ([#241](https://github.com/KarpelesLab/cverif/pull/241))
- *(c)* the address one past the end of a string literal is not null ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- *(c)* a program not told its weak pragmas takes every symbol for weak ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- *(c)* a callee given the address of a weak symbol may get a null pointer ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- *(c)* the address of an object the image does not hold is not null ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- *(report)* count a word that a proved path reads in bytes declared unknown, in every kind of image ([#240](https://github.com/KarpelesLab/cverif/pull/240))
- *(image)* move a declared range section by section in the second placement of an object ([#240](https://github.com/KarpelesLab/cverif/pull/240))
- *(scripts)* book the unproved bytes of a range under the functions that hold them ([#240](https://github.com/KarpelesLab/cverif/pull/240))
- *(ct)* make the checks of callees later when the first part had no time ([#237](https://github.com/KarpelesLab/cverif/pull/237))
- *(ct)* a check given up for memory is not taken for a slow one ([#237](https://github.com/KarpelesLab/cverif/pull/237))
- *(c)* read an explicit __builtin_NAME call as the compiler's built-in ([#242](https://github.com/KarpelesLab/cverif/pull/242))
- *(report)* end a range of the report where its section or its kind changes ([#240](https://github.com/KarpelesLab/cverif/pull/240))
- *(report)* list the code that --unknown names in an ELF file or object ([#240](https://github.com/KarpelesLab/cverif/pull/240))
- *(verify)* keep the proof of two unrolled loops under a larger work limit ([#239](https://github.com/KarpelesLab/cverif/pull/239))
- *(ct)* name the callees a check that did not run left unchecked ([#237](https://github.com/KarpelesLab/cverif/pull/237))
- *(verify)* tell a share of the run from --time-limit, and try again ([#237](https://github.com/KarpelesLab/cverif/pull/237))
- *(verify)* leave what a function waits for out of its time limit ([#237](https://github.com/KarpelesLab/cverif/pull/237))
- *(report)* end a set-aside range where its reason changes ([#240](https://github.com/KarpelesLab/cverif/pull/240))
- *(image)* make unknown ranges that touch one piece of memory ([#240](https://github.com/KarpelesLab/cverif/pull/240))

### Testing

- *(mem)* under a limit on the address space a run goes on to its report ([#241](https://github.com/KarpelesLab/cverif/pull/241))
- *(fp)* check the fused multiply-add against the exact result, not the host's ([#241](https://github.com/KarpelesLab/cverif/pull/241))
- *(verify)* read the unrolled fixtures whatever line ends the checkout gave them ([#239](https://github.com/KarpelesLab/cverif/pull/239))
- *(verify)* account for the thread-local of the musl build's heap ([#241](https://github.com/KarpelesLab/cverif/pull/241))
- *(c)* ordinary calls of a program's own strcmp and memcmp, hosted and freestanding ([#242](https://github.com/KarpelesLab/cverif/pull/242))
- *(c)* built-ins that reach a function by an alias ([#242](https://github.com/KarpelesLab/cverif/pull/242))
- *(c)* a program's memcmp, strcmp, strcpy and strchr against their references ([#242](https://github.com/KarpelesLab/cverif/pull/242))
- *(verify)* compare report lines whatever the width of their times ([#237](https://github.com/KarpelesLab/cverif/pull/237))
- *(verify)* pin that a range of unknown bytes over RAM leaves the initial values as they are ([#240](https://github.com/KarpelesLab/cverif/pull/240))
- *(c)* a kept strlen call whose result's test the stored bytes decide ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- *(c)* lengths the compiler computes from the stores before strlen ([#238](https://github.com/KarpelesLab/cverif/pull/238))
- *(mem)* the functions after one given up for memory are verified ([#241](https://github.com/KarpelesLab/cverif/pull/241))
- *(mem)* what is given back to the system ends where its range ends ([#241](https://github.com/KarpelesLab/cverif/pull/241))
- *(mem)* the heap against a model of its blocks ([#241](https://github.com/KarpelesLab/cverif/pull/241))
- *(mem)* the mappings of a run, and what is said when they run out ([#241](https://github.com/KarpelesLab/cverif/pull/241))
- *(verify)* a second turn has the time of the turn given up back ([#237](https://github.com/KarpelesLab/cverif/pull/237))
- *(verify)* the second attempt of a function has its own time limit ([#237](https://github.com/KarpelesLab/cverif/pull/237))
- *(c)* give each built-in test a scratch directory of its own ([#242](https://github.com/KarpelesLab/cverif/pull/242))
- *(c)* explicit built-ins with a function of that name in the program ([#242](https://github.com/KarpelesLab/cverif/pull/242))
- *(verify)* waits, shares and the time limit of a function ([#237](https://github.com/KarpelesLab/cverif/pull/237))
- *(image)* split unknown ranges in a relocatable object ([#240](https://github.com/KarpelesLab/cverif/pull/240))
- *(report)* pin the totals of ranges that overlap ([#240](https://github.com/KarpelesLab/cverif/pull/240))

## [0.2.6](https://github.com/KarpelesLab/cverif/compare/v0.2.5...v0.2.6) - 2026-12-20

### Fixed

- *(verify)* compare initial bytes across memory splits at linker labels
- *(c)* share alternative source text while planning caller checks
- *(ct)* check the binary's timing on source paths cut by the depth limit
- *(explain)* keep binary summaries partial at the term memory limit

### Performance

- *(explain)* keep string labels only for symbols in each report graph
- *(c)* share changed declarations across function signatures
- *(verify)* leave room for growing workers under an 8 GiB scheduling target
- *(c)* retain source comparison records only for defined functions
- *(c)* index names and object sizes when binding large firmware images
- *(c)* avoid copying generated token streams and release parser scratch memory

## [0.2.5](https://github.com/KarpelesLab/cverif/compare/v0.2.4...v0.2.5) - 2026-12-20

### Added

- *(verify)* allow a separate work limit for library contracts
- *(asm)* verify Thumb PC reads and level-zero return addresses
- *(rust)* prove captured byte fills lowered to Arm memset
- *(rust)* infer numeric array elements from fill arguments
- *(rust)* verify slice fill_with and stateful local closures
- *(rust)* verify in-place rotations of arrays and bounded slices
- *(verify)* prove zip bounds selected by input comparisons
- *(rust)* verify 128-bit pointer transfers, swaps and replacement
- *(rust)* follow size-optimized zip and chunk copy helpers
- *(rust)* verify in-place ASCII case conversion and mutable strings
- *(rust)* check volatile f32 reads and writes as exact word events
- *(verify)* align unrolled stores by byte counts at loop arrivals
- *(rust)* verify functions returning the never type or an empty enum
- *(verify)* prove Thumb copies carrying a source word on the stack
- *(verify)* bound shrinking Rust slices by their input lengths
- *(rust)* verify ASCII trimming of strings and byte slices
- *(rust)* verify fixed-width overlapping array windows and loop patterns
- *(verify)* finish unrolled loop remainders inside inlined calls
- *(rust)* verify zipped copies in either order with same-width integer casts
- *(rust)* verify unaligned raw reads and writes of 128-bit integers
- *(rust)* verify fixed-width slice chunk views and flattening
- *(rust)* verify slice membership, binary searches and partition points
- *(rust)* verify full-width i128 and u128 midpoint and abs_diff
- *(rust)* verify sortedness on slices and iterators
- *(rust)* infer nested generic calls from free function parameters
- *(rust)* verify min_by and max_by iterator comparators
- *(rust)* drop discarded guard results after their block and arm locals
- *(rust)* infer generic arguments from declared runtime results

### Documentation

- *(thumb)* mark countdown assembly as text for rustdoc

### Fixed

- *(verify)* retry the inlined call after an omitted library call
- *(fp)* explain rounded reciprocal products allowed by unit options
- *(c)* use local array declarations and the definition for storage
- *(c)* separate private indexed statics before volatile accesses
- *(asm)* accept complete wide Thumb NOPs in alignment padding
- *(ct)* keep unrelated globals public when borrowing a stack field
- *(c)* retain repeated unsigned quotients across function calls
- *(c)* honor standard aliasing for locals exposed to calls
- *(c)* read GCC aliasing flags for units without debug records
- *(inputs)* read single-letter hex sizes in compact nm tables
- *(c)* recognize malloc followed by a full zero fill as calloc
- *(coverage)* exclude infeasible paths through unnamed read-only tables
- *(c)* compare folded strcat at a known terminator
- *(c)* recheck allocation overlaps under hosted freshness rules
- *(c)* retain variable row sizes on array parameters
- *(c)* distinguish borrowed static addresses from escaping pointers
- *(memory)* follow null checks through chained pointer arithmetic
- *(verify)* allow inlined memcmp after a local copy
- *(verify)* allow aggregate returns copied out of the active stack frame
- *(asm)* bind repeated local helpers by their section layout
- *(report)* mark timing coverage inconclusive with no completed paths
- *(report)* allow in-crate report fixtures to initialize object metadata
- *(c)* use gnu17 as the default dialect for GCC 8 through 10
- *(verify)* require data differences under every viable source reading
- *(c)* derive ACLE macros from each unit's Arm options and compiler
- *(c)* honor the newlib feature fallback on GCC before 14
- *(verify)* keep modeled math names on calls through library stubs
- *(c)* recognize guarded header queries in GCC and clang units
- *(asm)* compare each mapped copy of a naked C assembly body
- *(verify)* stop memory comparisons at work and time limits
- *(verify)* find the loop entry in merged Thumb-1 byte conversions
- *(rust)* prove consecutive unrolled byte scans
- *(rust)* keep raw address formation separate from typed dereferences
- *(verify)* find Rust loop cuts in outlined slice helpers
- *(verify)* keep symbolic VLA fills paired with their source calls
- *(asm)* compare rotations in Thumb extend instructions
- *(verify)* prove unrolled Rust copies with loop-local stack words
- *(rust)* check partially overlapping raw pointers and shared references
- *(rust)* match zipped copies through linked ABI wrappers
- *(verify)* keep untouched leaf registers across calls with local byte arguments
- *(rust)* recognize outlined v0 reductions, reverse iteration and zip inputs
- *(rust)* verify private constant-specialized generics through their sole caller
- *(rust)* follow legacy accumulator, reverse and zip iterator helpers
- *(rust)* follow v0 iterator helpers in size-optimized Thumb builds
- *(rust)* follow legacy iterator helpers emitted for size
- *(cli)* diagnose every unmatched --only selector
- *(loops)* retain checked field accesses across inlined scans
- *(c)* keep scalar field bounds for exposed GCC locals in mixed builds
- *(loops)* verify the first iteration before relating hoisted fields

### Performance

- *(verify)* compare reordered byte fills and finish alignment paths
- *(rust)* execute local memcpy wrappers for inline memory effects
- *(verify)* compare ordered byte writes with packed stores directly
- *(verify)* check short paths before pairing a scan with multiple loops
- *(verify)* skip loop counter guesses against saved registers on the stack
- *(verify)* try merged proof first for predicated Rust loops
- *(verify)* prove disjoint byte loads with one range check
- *(verify)* prove copy bounds via end pointers and trailing stores
- *(rust)* prove slice writes from temporary byte arrays in loops
- *(thumb)* prove Thumb-1 countdowns that update two addresses
- *(rust)* borrow crate names when resolving concrete associated items
- *(thumb)* skip pure countdown iterations with two exact exits
- *(loops)* skip induction for acyclic leaf functions
- *(rust)* share crate module and alias tables across block scopes
- *(rust)* restrict trait import scans to the importing module
- *(rust)* schedule Cargo dependents when their last library is ready
- *(rust)* index Cargo settings by crate root for loading and assembly

### Testing

- *(rust)* distinguish mutable str borrows from raw str pointers
- *(rust)* check high bytes in unrolled little-endian u128 writes
- *(rust)* reject normal returns in byteorder marker defaults
- *(rust)* catch wrong byte order in linked slice conversions
- *(rust)* link the object compiled for each memory fixture
- *(keeps)* cover local byte arguments and live pointers across calls ([#203](https://github.com/KarpelesLab/cverif/pull/203))
- *(rust)* isolate concurrent Thumb fixture compilations
- *(loops)* record unrolled branch regression weights and invalidate old results
- *(verify)* allow an inherited timing violation to become inconclusive when its callee stops

## [0.2.4](https://github.com/KarpelesLab/cverif/compare/v0.2.3...v0.2.4) - 2026-12-19

### Added

- *(cli)* --memory-limit, a limit on memory the run backs off under
- *(mem)* count the bytes in allocations
- *(cli)* give a function up when memory runs out, and write the report
- *(c)* lay out structures as the unit's -fpack-struct says
- *(asm)* give inline asm operands in floating-point registers a meaning

### Documentation

- *(limits)* what the results of a run say when a function was given up
- say how the compiler of each unit is known
- *(verify)* state what the analysis of kept registers assumes a routine is handed
- *(how-it-works)* where a local whose address decides a branch is placed
- *(verify)* say how a callee's loop may move the stack pointer

### Fixed

- *(cache)* keep no result the run decided, whatever its words
- *(ct)* say that the timing of a marked function was not checked when its verification did not end
- *(verify)* say what a placement given up leaves open, and claim no timing it did not check
- *(verify)* leave nothing on its thread of a verification that unwinds
- *(c)* answer for a sanitizer GCC lacks under the compiler the image names alone, and say so
- *(c)* establish the compiler of each unit from the unit's own evidence
- *(verify)* make the checks of callees and the other functions on one pool of workers
- *(verify)* a word a callee hands back, or a caller hands over, may be a frame address
- *(verify)* never verify more functions at once than -j under --timeout
- *(c)* answer for a sanitizer GCC lacks only where GCC is known to have built the unit
- *(c)* give the functions after an optimize pragma the stack protector it names
- *(c)* read an optimize attribute that names the stack protector only
- *(c)* tell an object of one pointer type from a store through another
- *(verify)* read a RAM function's own literal pool, and name what code in RAM rests on
- *(c)* let the binary leave out an output call that writes nothing
- *(verify)* a word read from unknown stack contents may be a frame address
- *(cache)* bump the format for the placement of locals that decide a branch
- *(verify)* place a local whose address decides a branch where the binary's test has it
- *(c)* keep an access through an unknown pointer off a local whose lifetime ended
- *(c)* keep the unit's options after a pragma that names the stack protector only
- *(fp)* fuse a product with a sum of another statement under -ffp-contract=fast
- *(cache)* key cached results on the crates that share a name
- *(c)* take puts, putchar and fwrite for the printf call the compiler replaced
- *(rust)* verify a Cargo build that links two packages of one crate name
- *(image)* read code and data from an allocated section whatever type ld gave it
- *(asm)* compare a routine with the global definition, not a weak one of another file
- *(asm)* a line that starts with # is a comment where GNU as reads one
- *(c)* answer 0 for a sanitizer GCC does not have in a unit GCC built
- *(c)* lay out structures under #pragma pack as the compilers do
- *(verify)* keep a register saved around a loop that pushes and pops

### Performance

- *(c)* hold the tokens of the units in runs they share

### Testing

- *(asm)* take the compiler away from the image, not from the options, where a header needs it
- *(verify)* give functions up at many points of a run, and compare the others
- *(c)* keep the memory of many units with one device header bounded
- *(verify)* branches decided by the address of a local, and their mutants
- *(c)* build the pack mutant whatever line ends the checkout has

## [0.2.3](https://github.com/KarpelesLab/cverif/compare/v0.2.2...v0.2.3) - 2026-12-18

### Added

- *(verify)* follow each compiler's vector convention, with lanes of any integer width
- *(verify)* compare calls that return a vector in core registers
- *(c)* read and write the lanes of GNU vectors by subscript

### Documentation

- describe the limits that grow with the loops of a function
- *(ct)* describe the timing of aligned routines and of data-dependent ones
- *(ct)* describe violations not confirmed under --timeout
- describe the queues and the not-started results of a run under --timeout
- describe where may_alias and vector accesses alias
- describe vectors under hard float and lanes of other widths
- *(ct)* describe the timing proof of copies and fills
- describe the limits on inlined loops and cut points
- describe vector lanes, calls and aliasing
- describe which accesses may_alias covers

### Fixed

- *(c)* tell two accesses apart only where the compilers do
- *(c)* GCC builds with strict aliasing at -Oz and -Ofast too
- *(c)* read a structure that holds an array of char as its GCC version does
- *(c)* read a structure that holds an array of char as GCC does
- *(c)* let an access through a union alias what the compilers let it
- *(verify)* prove hundreds of polling loops in a row
- *(ct)* say what the time of a string or division routine depends on
- *(ct)* prove a routine for aligned blocks constant time for those blocks
- *(ct)* report only confirmed violations when --timeout stops the checks of callees
- *(report)* count functions not started and timing not checked at the run deadline
- *(verify)* check constant-time functions and their callees first under --timeout
- *(cache)* refresh results for the narrower aliasing after the vector calls
- *(c)* keep unions that hold a vector or a may_alias member as they were
- *(c)* give may_alias outside a typedef to the type it is written on
- *(c)* mark only the type a may_alias typedef declares
- *(c)* tell vector accesses apart by type instead of program-wide
- *(verify)* report a difference that no indeterminate read takes part in
- *(ct)* keep the path check for a routine marked with a secret address or length
- *(ct)* prove copies and fills constant time by their contract proof
- *(verify)* follow as many inlined loops as the binary has
- *(cache)* refresh results for per-access may_alias
- *(c)* follow may_alias per access instead of program-wide
- *(verify)* name the local and the missing clobber at a supervisor call
- *(c)* diagnose non-ASCII escapes in string and character literals
- *(verify)* prove which registers survive direct recursion
- *(verify)* follow freestanding memory routines for implicit fills and copies

### Performance

- *(ct)* give a callee check the clock cut short less time in later rounds
- *(verify)* start other functions on the workers the constant-time checks leave idle
- *(verify)* try the interfaces of clones on the worker threads

### Testing

- *(ct)* a routine marked with a secret address or length is not proved by its contract
- *(ct)* cut the checks of callees at every round and compare with the complete run
- *(c)* cover may_alias placements, typedef forms and vector lanes
- *(c)* cover may_alias in other units, in use, inlined and in loops
- *(asm)* cover supervisor calls given the address of a local
- *(verify)* keep ELF headers outside the freestanding coverage fixture

## [0.2.2](https://github.com/KarpelesLab/cverif/compare/v0.2.1...v0.2.2) - 2026-12-16

### Added

- *(rust)* verify ordinary, wrapping, overflowing and saturating powers
- *(rust)* verify strip_prefix and strip_suffix on str and byte slices
- *(rust)* prove strict and checked powers for integer bases through 64 bits
- *(rust)* check mixed signed and unsigned addition and subtraction
- *(rust)* check strict integer operations in every overflow mode
- *(rust)* borrow and update local Option payloads in place
- *(verify)* prove aligned Rust memmove loops in both directions
- *(rust)* run mapped inputs of zipped iterators in pull order
- *(cli)* compare Rust static data without a function definition
- *(rust)* resolve const array lengths alongside unrelated local traits
- *(rust)* infer const table dimensions from array result types
- *(rust)* evaluate fixed scalar arrays and checked const table lookups
- *(rust)* pass nested transparent wrappers through their scalar ABI
- *(rust)* specialize inherent constant calls with independent impl arguments
- *(rust)* keep the lexical scope of block-local generic const functions
- *(c)* verify four-lane integer vectors under base AAPCS32
- *(rust)* evaluate generic free const functions in their defining crate

### Documentation

- *(verify)* clarify how alignment trials are reported

### Fixed

- *(c)* honor freestanding library semantics from --options
- *(cache)* refresh results for Rust powers, slice methods and second returns
- *(verify)* track private volatile struct members across second returns
- *(term)* keep large repeated products shared during normalization
- *(sat)* diagnose invalid watches during propagation and check for stale entries
- *(rust)* distinguish strict overflow from Cargo profile checks
- *(cache)* refresh results for prototype conflicts and Rust arithmetic
- *(verify)* share the per-function deadline across retries
- *(c)* diagnose incompatible external return declarations at calls
- *(verify)* qualify linked division helpers even with a source definition
- *(verify)* prove signed 32-bit division across wrapping overflow
- *(cache)* refresh aligned move proofs and caller dependencies
- *(rust)* follow size-optimized slice range and swap helpers
- *(rust)* execute outlined slice operations and linked short moves
- *(cache)* refresh proofs for vector returns, build retries and Rust evaluation
- *(verify)* keep paths and coverage with the stricter build retry

### Testing

- *(rust)* isolate linked Thumb runtime builds by target
- balance CI shares with timings from both green v0.2.1 runs

## [0.2.1](https://github.com/KarpelesLab/cverif/compare/v0.2.0...v0.2.1) - 2026-12-15

### Added

- *(rust)* match macro pattern and lifetime captures
- *(rust)* resolve qualified calls through generic trait objects
- *(rust)* move guard-valued block results before local cleanup
- *(rust)* resolve local const functions and nested constant declarations
- *(rust)* specialize const-generic unit struct owners for associated calls
- *(rust)* track optional guard ownership in statement matches
- *(rust)* verify optional iterator pairs from enumerate and zip
- *(rust)* specialize dynamic trait methods for generic word arguments
- *(rust)* evaluate f32 and f64 constants and static initializers at target precision
- *(rust)* evaluate inherent const functions with concrete owner bindings
- *(rust)* evaluate Cargo dependency const calls in the defining crate
- *(rust)* evaluate inline const blocks and array length expressions
- *(rust)* specialize struct operators for type and const parameters
- *(rust)* resolve associated word types in dynamic trait methods
- *(rust)* scope optional guard extraction to each while-let iteration
- *(rust)* move optional guards through Some patterns and checked unwrap
- *(rust)* evaluate scalar const functions, loops and checked integer operations
- *(rust)* track local Option take and replace across ordinary values
- *(rust)* verify overloaded compound assignments on concrete structs
- *(rust)* transfer local optional guards with take and replace
- *(rust)* infer primitive generic arguments from associated type equalities
- *(rust)* dispatch unary negation and not through concrete struct operators
- *(rust)* check slice splits, fixed chunks and optional tuple bindings
- *(rust)* resolve by-value arithmetic and bit operators on concrete structs
- *(rust)* track nested optional scalars, flatten and zip local options
- *(rust)* clean up the active payload of local optional guards
- *(rust)* preserve borrowed Future state across awaits
- *(rust)* verify eager Option and Result operands and borrowed callbacks
- *(rust)* lower assignments as unit tails and allow methods on block values
- *(rust)* resolve type-qualified scalar comparisons through parameter bounds
- *(rust)* resolve scalar comparisons through declared generic bounds
- *(rust)* verify fieldless enum components of native structs and tuples
- *(rust)* verify native Option<NonNull<[T]>> pairs
- *(rust)* compare borrowed scalar values and resolve qualified comparison methods
- *(rust)* verify NonNull slice pointers and their raw metadata
- *(rust)* check scalar patterns and exhaustive nested tagged matches
- *(rust)* resolve Clone, PartialEq and default variants on fieldless enums
- *(rust)* verify NonNull address constructors and inferred casts
- *(rust)* drop fixed arrays of guards in increasing index order
- *(rust)* accept declared scalar layouts for variants of fieldless enums
- *(rust)* resolve derived enum comparison methods and qualified Ord calls
- *(rust)* compare fieldless enum discriminants under validated derives
- *(rust)* verify thin NonNull values and nullable pointer options
- *(rust)* verify scalar comparisons, partial ordering and chained tie breakers
- *(rust)* verify explicit drop and forget calls for owned guards
- *(cli)* expose the per-path verification step limit
- *(cli)* allow raw Mainline images to declare CCR.UNALIGN_TRP clear
- *(rust)* drop nested owners in field order and replace owned fields
- *(rust)* dispatch generic impl fields and local borrows through declared trait bounds
- *(rust)* track local guard moves, replacement and conditional cleanup
- *(rust)* verify inline supervisor calls with explicit Thumb registers
- *(rust)* verify paired Thumb memory transfers and naked jump tables
- *(rust)* follow reference conversions through a temporary NonNull
- *(rust)* verify pointer address mapping, alignment offsets and raw address macros
- *(rust)* apply generic alias defaults in declaration order and scope
- *(rust)* verify tuple patterns in if let, while let and let-else
- *(rust)* verify char variants with an explicit empty word from the build
- *(rust)* verify explicit tags and timing marks for raw pointer variants
- *(rust)* resolve module and block generic type aliases in their defining scopes
- *(rust)* check borrowed Option, Result and Poll pointers and their timing marks
- *(rust)* verify tuple matches with guards and borrowed fields
- *(rust)* verify NonZero payloads and unit variants in Result and Poll
- *(fp)* prove linked i64 and u64 conversions to f32 and f64
- *(rust)* match scalar ranges and constants in data enum fields
- *(rust)* preserve float bits in native Option, Poll and Result
- *(rust)* check bool and char validity on the selected Result arm
- *(rust)* resolve block-local type aliases with structs and constants
- *(rust)* verify single-byte bool variants and match literal payloads
- *(fp)* verify linked binary32 widening and enforce signalling NaN preconditions
- *(rust)* match nested data enum patterns directly
- *(rust)* verify local From implementations and named error conversions
- *(fp)* prove linked 32-bit integer conversion helpers against exact IEEE bits
- *(rust)* verify nested data enums and configured ARM EABI repr(C) tags
- *(rust)* verify derived and contextual Default values
- *(rust)* check mixed-width Results and 64-bit Option, Result and Poll layouts
- *(rust)* verify array and struct payloads in data enums
- *(rust)* resolve local trait aliases during dynamic dispatch
- *(rust)* account for Sized-only and by-value methods in trait object layouts
- *(rust)* verify dynamic calls through local supertrait vtables
- *(rust)* verify primitive From and Into calls and convert Result residuals
- *(rust)* verify derived equality and cloning on local records
- *(rust)* follow retained generic async constructors and verify per-instance layouts
- *(rust)* check associated type equalities after generic trait arguments
- *(rust)* verify by-value data enum arguments and results on Thumb
- *(rust)* call inherited methods from generic record and primitive parameters
- *(rust)* substitute child trait arguments across local supertrait chains
- *(rust)* infer type and const arguments for local async functions
- *(rust)* specialize Future implementations for type and const arguments
- *(rust)* match concrete poll signatures to Future implementations
- *(rust)* follow Pin::new borrows through polling and reborrowing
- *(rust)* check local integer returns with an explicit elided tag
- *(rust)* verify separately emitted Future::poll methods
- *(rust)* verify native Poll arguments and returns with scalar payloads
- *(rust)* follow local Future implementations across polls and awaits
- *(rust)* discover external modules declared by imported macros
- *(rust)* select a supertrait impl by its primitive arguments
- *(rust)* resolve block imports in their lexical scope
- *(rust)* verify whole enum assignment through mutable references
- *(rust)* resolve inherited local trait methods, constants and projections
- *(rust)* check optional poll results, map_ok and map_err
- *(rust)* check ready! and Poll result error propagation
- *(rust)* verify async constructors with explicit frame layouts
- *(rust)* resolve declarative macro globs in their own namespace
- *(rust)* check qualified Future::poll calls and scoped noop wakers
- *(rust)* preserve local tuple fields in borrowing patterns
- *(rust)* preserve deferred local futures across suspension
- *(rust)* match nested Poll results and parse compound future output types
- *(rust)* verify aggregate async outputs, error propagation and Poll::map
- *(rust)* check delayed pinning, direct PollFn calls and opaque polling contexts
- *(rust)* bind private macro re-exports at their use declarations
- *(rust)* resolve macro paths, named imports and nested Cargo exports
- *(rust)* specialize compound type arguments and match complete v0 types
- *(rust)* infer generic arguments from records, tuples, variants and pointers
- *(rust)* bind explicit reference patterns to active enum fields
- *(rust)* verify borrowed data enums with explicit integer tags
- *(rust)* verify polling and resumption of local async blocks and functions
- *(rust)* verify local Poll variants and readiness checks

### Changed

- *(rust)* identify boolean ABI scalars by their exact discriminants

### Documentation

- *(rust)* show how to verify suspension and detect a changed callback

### Fixed

- *(data)* preserve ambiguous function pointer identities in initializers
- *(cache)* refresh proofs for Rust block items, drops, trait calls and macros
- *(cache)* invalidate proofs for Rust const, iterator, dynamic and drop semantics
- *(cache)* refresh proofs for cross-crate constants and alias defaults
- *(rust)* require braces around compound alias arguments and preserve shifts
- *(cache)* invalidate proofs after Rust constant, ownership and trait changes
- *(cache)* invalidate results after Rust split, dispatch and ownership changes
- *(c)* resolve freestanding memory built-ins without string.h
- *(cache)* invalidate prior Rust standard path resolution results
- *(rust)* preserve core and std paths in qualified associated types
- *(cache)* distinguish Rust closure, cleanup, operator and future semantics
- *(rust)* reject eager arguments with unmodeled guard destruction
- *(cache)* separate Rust comparison and native aggregate proofs
- *(cache)* distinguish proofs for native Rust enum and pointer layouts
- *(rust)* check full words for standalone boolean enum parameters and returns
- *(cache)* invalidate earlier proofs for Rust comparisons, NonNull and explicit cleanup
- *(rust)* follow linked Ordering comparison helpers
- *(cache)* separate implicit register inputs and expanded Rust dispatch proofs
- *(c)* read GNU file-scope register variables from the function entry
- *(verify)* honor RUST_MIN_STACK on named verification threads
- *(asm)* verify every distinct address of a repeated function
- *(cache)* invalidate proofs for updated Rust ownership and Thumb assembly checks
- *(verify)* match SVC input pointers to escaped stack objects
- *(asm)* compare Thumb dual transfers, table branches and decrement-before loads
- *(verify)* prove signed division remainder bounds by reversing unsigned negation
- *(rust)* follow the linked modular inverse in pointer alignment checks
- *(cache)* distinguish expanded Rust variant and pattern checks
- *(rust)* follow linked Option and Result methods and try conversions
- *(cache)* distinguish generic Rust type alias expansion
- *(rust)* check linked NonZero constructors and accessors in callers
- *(cache)* account for exact 64-bit float conversion proofs
- *(cache)* invalidate verdicts after range patterns and CLZ changes
- *(rust)* execute linked Arm helpers for unaligned reads and writes
- *(library)* require a helper’s own contract before using alias proofs
- *(rust)* recognize bounded memcpy between distinct private ABI buffers
- *(cache)* account for inherited vtables and aggregate enum payloads
- *(rust)* separate generic closers from adjacent let initializers
- *(cache)* invalidate older trait and data enum verification results
- *(rust)* infer Poll arguments without assuming a Result layout
- *(rust)* follow emitted Ready::poll code in size-optimized executors
- *(rust)* distinguish macro prelude conflicts from repeated imports
- *(rust)* guard Poll payload loads so invalid placeholders cannot exclude Pending paths
- *(rust)* resolve nested record arguments without exposing private layouts

### Performance

- *(verify)* parallelize independent ambiguous symbol trials
- *(solver)* count leading zeros with a balanced tree

### Testing

- *(rust)* normalize embedded guard and NonNull fixtures before multiline edits
- *(rust)* normalize CRLF before mutating generic impl bodies on Windows
- *(rust)* verify scalar enum patterns with native empty encodings
- *(rust)* share the rustc fixture helper across module tests
- *(rust)* normalize CRLF before matching multiline fixture edits
- *(rust)* isolate concurrent fixture builds by process
- *(rust)* require a mismatch for each mutated async executor

## [0.2.0](https://github.com/KarpelesLab/cverif/compare/v0.1.20...v0.2.0) - 2026-12-15

### Added

- *(rust)* check native Option and Result pairs with byte and halfword payloads
- *(rust)* verify core's default pin_drop from matching rust-src
- *(rust)* accept explicit build layouts for borrowed structs
- *(verify)* prove Thumbv6-M copy loops with stack spills
- *(rust)* verify inline Thumb loads and stores through raw pointers
- *(rust)* check packed and aligned repr(C) records through references
- *(verify)* prove unrolled Rust compiler_builtins copies and retain newlib invariants
- *(rust)* resolve lifetime-only guards and check writes with known layout
- *(rust)* retain disjoint slice borrows for concrete primitive specializations
- *(rust)* instantiate 128-bit type arguments and match their signed v0 symbols
- *(rust)* check tracked caller locations at native ABI boundaries
- *(rust)* infer generic slice elements and check length guards
- *(rust)* resolve direct naked assembly branches to named functions
- *(verify)* prove normalized unsigned long division by quotient digits ([#149](https://github.com/KarpelesLab/cverif/pull/149))
- *(rust)* check naked Thumb functions by assembly identity
- *(rust)* capture explicit type arguments and parse linted statements and match arms
- *(rust)* verify NonZero arithmetic, bit counts and sign changes
- *(rust)* verify powers of two, multiples and integer logarithms
- *(thumb)* verify saturating SIMD byte and halfword arithmetic
- *(rust)* expand macro_use extern crate imports from resolved Cargo sources
- *(rust)* resolve unshadowed std NonZero and optional integer paths
- *(rust)* verify NonZero integers from 8 to 64 bits including packed arrays
- *(rust)* verify long fills through linked memset and Arm memory routines
- *(rust)* check forward zipped numeric copies against linked memory routines
- *(rust)* match variable-length slice copies to verified memory helpers
- *(rust)* follow same-name Cargo re-exports without accepting competing runtime definitions
- *(rust)* compare and clamp NonZero integers and optional values
- *(rust)* resolve unshadowed std memory re-exports
- *(rust)* resolve prelude layout queries and explicit unsized value types
- *(rust)* infer NonZero method arguments and resolve qualified function items
- *(rust)* check Euclidean division, rounding and overflow-safe midpoints
- *(rust)* verify offset_of! on records with known field layouts
- *(rust)* resolve generic NonZero words, optional aliases and layout queries
- *(rust)* compare scalar Ord bounds and clamp in argument order
- *(rust)* verify equal-size numeric transmute and transmute_copy operations
- *(rust)* evaluate optional array and slice ranges with get and get_mut
- *(rust)* verify native boolean pairs and arithmetic flags on Thumb
- *(rust)* compare panic paths up to external core abort calls on request
- *(rust)* verify nullable slice arguments and results in Option and unit Result
- *(rust)* borrow computed numeric values and access fixed arrays through raw pointers
- *(rust)* verify floating-point structs and larger uniform tuples on Thumb
- *(rust)* bound external slice addresses and verify wide conversions and UTF-8 views
- *(rust)* evaluate anonymous block constants and compile-time assertions
- *(rust)* verify unsigned carry chains and Thumb UMAAL multiply-adds
- *(rust)* resolve NonZero constructors and accessors passed as callbacks
- *(rust)* resolve angle-qualified primitive items and explicit receivers
- *(rust)* verify native slice and str result addresses, lengths and constant time
- *(rust)* verify NonZero words and zero-encoded Option values
- *(rust)* infer array element types from slice copies, clones and swaps
- *(rust)* verify arrays and slices with 128-bit elements
- *(rust)* preserve local array lengths before inferring element widths
- *(rust)* check aligned 128-bit references, pointer accesses and compound assignments
- *(rust)* pass native 128-bit integers across registers and the stack
- *(rust)* distinguish trait declarations from macros inside default bodies
- *(rust)* recognize explicit TryFrom and qualified fixed-array conversions
- *(rust)* resolve block constants before parsing statements and closure bodies
- *(rust)* check exact lengths for slice try_into array conversions
- *(rust)* recognize unshadowed core and std conversion traits during method lookup
- *(rust)* verify native pairs with floating-point fields on Thumb
- *(rust)* dereference numeric method receivers after checking trait shadowing
- *(rust)* resolve static trait items on empty marker enums and simple supertraits
- *(rust)* apply boolean and floating-point ABIs to transparent wrappers
- *(rust)* preserve named unit structs in Option and Result payloads
- *(rust)* project temporary fields and infer generic constructors in return expressions
- *(rust)* preserve ownership and length of array rest bindings
- *(rust)* distinguish transitive glob reexports from competing dependency versions
- *(rust)* destructure nested arrays tuples and records in let bindings
- *(rust)* resolve Cargo dependency globs through public exports and package edges
- *(rust)* follow scalar ABIs for transparent integer wrappers
- *(rust)* specialize destructor bodies for concrete generic guards
- *(rust)* short-circuit fallible folds and visits with Option or Result
- *(rust)* import macros from local files and inline modules in lexical order
- *(rust)* distinguish primitive type names from standard and local modules
- *(rust)* verify native pairs containing 64-bit integer fields
- *(rust)* preserve metadata fragments across macro expansion and cfg selection
- *(rust)* evaluate iterator reductions and stable keyed extrema
- *(rust)* accept diagnostic linker names and inert item attributes
- *(rust)* select enum variants by cfg before glob imports and discriminants
- *(rust)* pass zip and enumerate pairs through iterator callbacks
- *(rust)* check eager and lazy Option to Result conversions
- *(rust)* verify native integer records and equal-width tuples by value
- *(rust)* import local enum variants through module globs and reexports
- *(rust)* destructure scalar and reference tuple fields in closure parameters
- *(rust)* verify zero-extended unit-only Option and Result tags
- *(rust)* verify Result word pairs with a unit success or failure
- *(rust)* verify native tuples and repr(C) pairs of narrow and word integers
- *(rust)* check step_by after iterator callbacks and filtering
- *(rust)* preserve effects of unit expressions, bindings and closure arguments
- *(rust)* number iterator items after filtering and mapping callbacks
- *(rust)* verify indirect native array arguments and private copy bounds
- *(rust)* verify boolean option constructors and lazy option recovery
- *(rust)* verify eager expect messages and Result defaults
- *(rust)* check individual trait method names on memory and iterator calls
- *(rust)* resolve visibility and precedence for local module glob imports
- *(rust)* verify native array returns through element-aligned result storage
- *(rust)* require diverging panic macros to be unreachable
- *(rust)* resolve primitive arguments on local generic trait implementations
- *(rust)* preserve iterator callback order through skip, take and predicate limits
- *(rust)* verify iterator find, extrema and callback-driven item selection
- *(rust)* check array stores before a later use fixes the element type
- *(rust)* infer local numeric arrays from later fixed-size uses
- *(rust)* infer local trait method owners from an explicit receiver
- *(rust)* evaluate lazy map, filter, filter_map and inspect callbacks in order
- *(rust)* verify endian byte arrays for integers and floating-point values
- *(rust)* resolve labelled blocks and nested loop jumps by lexical scope
- *(rust)* infer independent record types for borrowed impl Trait arguments
- *(rust)* check Result callbacks and eager and lazy mapping defaults
- *(rust)* verify floating clamp, adjacent values, total order and angle conversions
- *(rust)* specialize borrowed record arguments through local trait bounds
- *(rust)* verify iterator searches, optional lookups and range reductions
- *(rust)* infer closure and loop outputs across optional and error exits
- *(rust)* type diverging if and match arms across returns and loop exits
- *(rust)* verify iterator reductions and short-circuiting closures
- *(rust)* verify native f32 and f64 arguments under both Thumb calling conventions
- *(rust)* direct early returns and question marks to the invoking closure
- *(rust)* resolve associated constants and types for concrete local impls
- *(rust)* verify ordered reverse, step and zip adapters over integer and char ranges
- *(rust)* destructure borrowed scalar arguments in local closures
- *(rust)* check local 128-bit division, remainder and zero-divisor paths
- *(rust)* preserve loop and return control flow inside expression blocks
- *(rust)* verify windows and forward, reverse and mutable chunk views
- *(rust)* check boolean atomics and mutable static atomic storage
- *(rust)* check full-width rotations, bit counts and byte order for local 128-bit integers
- *(rust)* verify compare-exchange outcomes, atomic minima and maxima
- *(rust)* verify step_by loops with checked nonzero strides
- *(rust)* evaluate checked, overflowing and saturating 128-bit methods and Option payloads
- *(rust)* verify 128-bit arithmetic, shifts and overflow obligations using bounded limbs
- *(rust)* verify paired zip iterators with distinct directions and lengths
- *(rust)* specialize const-generic buffer layouts and methods by usize length
- *(rust)* check atomic integer accesses and ordering barriers
- *(rust)* infer array literal types through borrows, calls and slice copies
- *(rust)* use expected record types for constructors and resolve associated function items
- *(rust)* run local guard destructors on lexical and early scope exits
- *(rust)* represent local i128 and u128 casts, masks and comparisons as two limbs
- *(rust)* verify ordered array, slice and string byte iterator adapters
- *(rust)* specialize generic records and impl methods for primitive owners
- *(rust)* check dynamic calls through borrowed trait objects with explicit vtable assumptions
- *(rust)* verify typed function pointers, callback targets and argument order
- *(rust)* include generic owner arguments in v0 method paths
- *(rust)* check string match arms, byte patterns and UTF-8 split_at
- *(rust)* resolve static storage through Cargo aliases and re-exports
- *(rust)* distinguish narrow native integers from extended C arguments and results
- *(rust)* verify straight-line Thumb asm templates with typed register operands
- *(rust)* verify matches and require nonpanicking assertion macros
- *(rust)* verify optional str range lookups and local Option<&str> values
- *(rust)* check native two-word tuples and aligned 64-bit integer arguments and results
- *(rust)* prove UTF-8 character boundaries before slicing str
- *(rust)* check local data-carrying enum variants, patterns and guards
- *(rust)* check byte and string comparisons, including linked memcmp calls
- *(rust)* follow external constants and primitive aliases across Cargo libraries
- *(rust)* verify static string and byte string references and copies
- *(rust)* verify static storage, initial bytes and cross-language linkage
- *(rust)* verify calls through Cargo libraries, aliases and re-exports
- *(rust)* lower loop expressions and typed breaks with nested control flow
- *(rust)* resolve Cargo dependency graphs and select compiled library roots
- *(rust)* lower nested question marks and let-else variant bindings
- *(rust)* verify string and byte string literals and borrowed str views
- *(rust)* verify scoped block values and stateful closure captures
- *(rust)* prove digit conversions with checked, input-dependent radices
- *(rust)* resolve array methods alongside known core memory imports
- *(rust)* compare thin pointer addresses and check wrapping offsets and distances
- *(rust)* verify ASCII methods on char and u8, Unicode whitespace, control and UTF lengths
- *(rust)* model Unicode char values, escapes, conversions and surrogate-skipping ranges
- *(rust)* verify typed core memory calls and target layout queries
- *(rust)* verify Result payloads, matches and early error propagation
- *(rust)* check word Option arguments and results and propagate absent values with ?
- *(rust)* erase lifetime-only generics and match negative const arguments
- *(rust)* verify raw transfers, byte fills, swaps and replacements
- *(rust)* explicitly sequence call arguments, operands and assignment places
- *(rust)* resolve standard core pointer and slice functions through module aliases
- *(rust)* run inclusive integer ranges through their final value without overflow
- *(rust)* evaluate local closures, move captures and lazy Option callbacks
- *(rust)* infer unsuffixed range bounds and comparison operands from loop bodies
- *(rust)* model raw pointer casts, offsets, unaligned and volatile methods
- *(rust)* specialize generic functions at typed source call sites
- *(rust)* specialize local trait methods and match v0 impl and default symbols
- *(rust)* propagate numeric constraints back to unannotated local initializers
- *(rust)* verify optional slice lookups and borrowed option patterns
- *(rust)* construct local Options with inferred or annotated payloads
- *(rust)* resolve inherent methods, sequence assignment calls and decode owner paths
- *(rust)* verify bounded slice copies, swaps, fills and reversals
- *(rust)* handle guarded Option matches and let patterns in branches and loops
- *(rust)* inherit lexical macro definitions across module files
- *(rust)* verify integer-repr enums with explicit discriminant validity
- *(rust)* lower match expressions with ranges, bindings and guards
- *(rust)* match nested macro repetitions and guard local binding hygiene
- *(rust)* split borrowed slices into checked views of shared storage
- *(rust)* evaluate checked and overflowing methods with Option and tuple results
- *(rust)* prove slice range bounds and evaluate endpoints once
- *(rust)* evaluate scalar constants, named array lengths and byte literals
- *(rust)* expand lexical macro_rules items and expressions and evaluate cfg!
- *(rust)* lower local tuples, component access and destructuring
- *(rust)* prove arithmetic overflow and division guards on each path
- *(rust)* lower borrowed and owned array and slice iterators to checked loops
- *(rust)* preserve fixed array values across initialization, copying and calls
- *(rust)* verify binary32 and binary64 expressions, bit moves and saturating casts
- *(rust)* resolve aliases and verify struct layout, construction and fields
- *(rust)* load external modules with their crate configuration and source locations
- *(rust)* model borrowed slices as pointer and length with checked accesses
- *(rust)* evaluate saturating operations, bit counts and integer methods
- *(thumb)* execute signed saturating DSP arithmetic and doubling forms
- *(rust)* verify borrowed places and require proofs for array subscripts
- *(rust)* resolve inline modules, use trees and qualified calls
- *(rust)* import crate roots, features and profiles from Cargo build messages
- *(rust)* decode full module paths in v0 and legacy function names
- *(rust)* select cfg and cfg_attr items from explicit build settings
- *(rust)* resolve extern C imports and link_name across source files
- *(rust)* verify half-open range loops and integer match arms
- *(rust)* bind crate-root functions by full v0 and legacy paths
- *(rust)* verify exported Thumb functions from Rust and mixed C sources
- *(rust)* tokenize Rust sources with original spellings and line numbers

### Documentation

- *(ct)* explain array copy bounds and rejected loop steps ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(rust)* describe string comparisons, local enum layouts and early returns
- *(rust)* explain specialization, word pair layouts, character and memory assumptions
- *(rust)* cover patterns, macro scope, method names and slice operations
- *(rust)* describe project inputs, arithmetic checks and data layout
- *(rust)* document Thumb builds, proof assumptions and syntax limits
- *(usage)* explain runtime scheduling under the run deadline ([#149](https://github.com/KarpelesLab/cverif/pull/149))

### Fixed

- *(ct)* recheck stale store effects before widening caller memory ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(ct)* retain a private output across a direct forwarding wrapper ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(ct)* keep bounded writes to borrowed outputs private across unrelated calls ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(rust)* execute LLVM outlined helpers on linked panic paths
- *(rust)* verify linked panic paths ending in terminal spin loops
- *(ct)* retain public fields in borrowed contexts across nested calls ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(ct)* track private stack arguments as borrowed secret data ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(ct)* exclude guarded secret stores to absent output parameters ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(ct)* check calls after failed indirect calls in a separate context ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(ct)* infer wrapper borrows from a proved linked wipe ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(ct)* verify shared getter returns at individual calls ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(ct)* preserve independently checked getter facts past a branch leak ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(ct)* bound linked leaf writes without assuming constant time ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(ct)* recheck wipe guarantees across initialization and finalization ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(ct)* carry the byte count through wrappers of checked wipes ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(ct)* withhold static pointer facts after an unchecked call ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(report)* explain when a bounded timing check limits its callers ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(ct)* carry caller-proven static pointer values into getters ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(rust)* verify local memory wrappers retained by rust-lld
- *(rust)* match out-of-line Drop methods by their full v0 trait path
- *(verify)* retain both runtime stubs and destinations in focused queues ([#149](https://github.com/KarpelesLab/cverif/pull/149))
- *(verify)* queue selected callers’ runtime checks under --only and --timeout ([#149](https://github.com/KarpelesLab/cverif/pull/149))
- *(ct)* keep public fields beside variable-length array copies ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(ct)* discard hypothetical stores after a failed loop or join proof ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(ct)* retain the word preceding an indexed store when the path proves it untouched ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(rust)* preserve exact addresses in naked assembly literals
- *(ct)* check public counters and conditional writes through byte 511 ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(rust)* require one location for naked assembly symbols
- *(ct)* bound secret copies by linked runtime arguments in freestanding builds ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(ct)* use a helper's public initialization of marked fields after return ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(verify)* preserve routine deadlines across source and binary contract checks ([#149](https://github.com/KarpelesLab/cverif/pull/149))
- *(ct)* retain public writes behind marked pointers at helper entry ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(ct)* carry conditional writes through nested initializer calls ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(rust)* resolve module shadows before recognizing numeric zip copies
- *(rust)* preserve NonZero validity for array elements and optional views
- *(rust)* respect disjoint external mutable slice borrows
- *(rust)* preserve standard library assumptions when folding named constants
- *(rust)* preserve non-null optional subslices of borrowed fixed arrays
- *(rust)* report matched native functions with unsupported calling attributes
- *(rust)* scope potential trait imports and incomplete declarations to each module
- *(rust)* match inline v0 symbols with a trailing crate backreference
- *(rust)* isolate field mismatches from padding under the C ABI
- *(sat)* save opt-in replay records when unwinding past the solver
- *(rust)* preserve macro-local binding and label hygiene through nested captures
- *(rust)* identify native array aggregate layout explicitly in reports
- *(ct)* recheck shared leaf calls with distinct public context fields ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(rust)* copy move closure state when passing named callbacks by value
- *(rust)* resolve projected aliases before choosing trait defaults
- *(rust)* keep cfg-unknown methods from falling back to readable trait bodies
- *(rust)* bound external slice and string arguments by the target allocation limit
- *(rust)* guard matches bindings and exported macro shadowing
- *(rust)* keep failed local macro expansions from falling through to imports
- *(rust)* preserve primitive type identity through aliases in generic calls
- *(rust)* reject ambiguous macro captures in closure parameters
- *(cli)* report standalone Rust overflow settings consistently
- *(cli)* report Rust build assumptions and reject empty Rust inputs
- *(ct)* recheck shared leaf helpers for callers passing public argument values ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(ct)* track a helper's writes to static scratch space across calls ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(verify)* queue runtime timing and division proofs before callers ([#149](https://github.com/KarpelesLab/cverif/pull/149))

### Performance

- *(c)* group regularly spaced read-only store exclusions ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(verify)* scan function definitions once before scheduling runtime proofs ([#149](https://github.com/KarpelesLab/cverif/pull/149))
- *(term)* normalize widened unsigned quotients and checks for the largest quotient
- *(term)* exclude conditional arms with incompatible forced bits

### Testing

- *(rust)* normalize Windows line endings before mutating Thumb fixtures
- *(rust)* check linked published crates and their mutants against the original sources
- *(ct)* require both serialization paths in the callback regression ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(ct)* require actual HMAC and Keccak caller coverage on firmware replays ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(verify)* initialize focused schedule options in the test fixture
- *(verify)* initialize the deadline in the fallback test options
- *(rust)* exercise panic boundaries on published byteorder crates
- *(rust)* reproduce proofs and changed binaries on three no_std crates
- *(rust)* exercise an out-of-line associated function through an alias
- *(rust)* cover cached build assumptions and LCOV source names
- *(ct)* isolate object files for parallel paper tests

## [0.1.20](https://github.com/KarpelesLab/cverif/compare/v0.1.19...v0.1.20) - 2026-12-14

### Fixed

- *(ct)* retain checked pointer spans across unrelated unread bodies ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(ct)* propagate bounded writes through marked pointer wrappers ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(ct)* preserve public fields beside fixed and nested secret stores ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(verify)* check reachable locals across followed sibling calls ([#110](https://github.com/KarpelesLab/cverif/pull/110))
- *(verify)* keep indirect calls modular on the final retry ([#138](https://github.com/KarpelesLab/cverif/pull/138))
- *(verify)* share the run deadline with preliminary clone trials ([#149](https://github.com/KarpelesLab/cverif/pull/149))
- *(c)* honor the extent of a distinct implicit guard object ([#110](https://github.com/KarpelesLab/cverif/pull/110))
- *(verify)* prove clamped signed and unsigned quotients equal ([#138](https://github.com/KarpelesLab/cverif/pull/138))
- *(verify)* match completed returns before a loop cut ([#138](https://github.com/KarpelesLab/cverif/pull/138))
- *(c)* retain record types for whole structure assignments ([#137](https://github.com/KarpelesLab/cverif/pull/137))

## [0.1.19](https://github.com/KarpelesLab/cverif/compare/v0.1.18...v0.1.19) - 2026-12-14

### Fixed

- *(verify)* honor deadlines through fallback library checks ([#149](https://github.com/KarpelesLab/cverif/pull/149))
- *(verify)* prioritize linked runtime proofs under the run deadline ([#149](https://github.com/KarpelesLab/cverif/pull/149))
- *(c)* account for nested member offsets under strict aliasing ([#137](https://github.com/KarpelesLab/cverif/pull/137))
- *(verify)* derive pointer alignment from all private call sites ([#151](https://github.com/KarpelesLab/cverif/pull/151))
- *(verify)* separate live stack slots from defined static objects ([#152](https://github.com/KarpelesLab/cverif/pull/152))
- *(c)* define the ARM GCC test-and-set value per translation unit ([#136](https://github.com/KarpelesLab/cverif/pull/136))
- *(verify)* match nested guard failures at the correct return ([#153](https://github.com/KarpelesLab/cverif/pull/153))
- *(verify)* retry a reversed pair of operand calls before inlining ([#150](https://github.com/KarpelesLab/cverif/pull/150))
- *(c)* use known GCC dialect defaults for floating-point contraction ([#154](https://github.com/KarpelesLab/cverif/pull/154))
- *(verify)* reject a missing local address store with a null witness

## [0.1.18](https://github.com/KarpelesLab/cverif/compare/v0.1.17...v0.1.18) - 2026-12-13

### Added

- *(verify)* compare straight-line naked calls with a noreturn tail
- *(asm)* verify linked address operands across naked asm statements

### Fixed

- *(loops)* retry failed nested induction by checking the inner paths
- *(verify)* compare division inputs through path-equivalent reads
- *(term)* bound distributed weighted sums and normalize nonnegative shifts
- *(c)* retry operand orders when an increment and a load interact
- *(term)* recognize a sign-extended register pair in division
- *(verify)* check timing marks on library aliases by name
- *(verify)* preserve library contracts in constant-time runs ([#148](https://github.com/KarpelesLab/cverif/pull/148))
- *(c)* keep a linker boundary at the address of a smaller object

### Testing

- *(library)* cover an int divisor passed to a signed 64-bit helper
- *(loops)* check both exposed stack addresses before the next call

## [0.1.17](https://github.com/KarpelesLab/cverif/compare/v0.1.16...v0.1.17) - 2026-12-13

### Added

- *(loops)* verify nested compiler scans and check every optimized MicroPython function
- *(loops)* split formatter paths at call returns and resume guided sampling
- *(loops)* prove inlined lexer arms and nested code state setup
- *(loops)* align inlined scans with conditional back edges and recover zero spills
- *(bench)* allow a per-function time limit in the MicroPython script
- *(loops)* align duplicated calls and preserve argument order across failed cuts
- *(loops)* prove peeled parser dispatch and its nested counting loops
- *(loops)* relate stack slots to fields initialized on a later path
- *(loops)* prove bounds on updated cursors in backward scans
- *(loops)* prove rotated bytecode dispatch and duplicated returns-twice calls
- *(loops)* check larger entry segments within a work budget
- *(verify)* follow individual inlined calls and refine loop selection for certified proofs
- *(loops)* preserve differences of caller counts across inlined loops
- *(loops)* split format dispatch and inlined search paths at shared branches
- *(joins)* prove nested inlined searches from shared caller paths

### Documentation

- *(micropython)* record full firmware proofs and allow time for optimized certification
- record five more MicroPython O2 proofs and remaining dependencies
- record nine new MicroPython O2 proofs and the ten remaining bounded functions

### Fixed

- *(loops)* match inlined guards and successive cursors on Nightly GCC 14
- *(joins)* keep existing loop cuts when a test immediately follows a call
- *(c)* account for expired locals when dereferencing a call result
- *(loops)* recover packed indices, scaled bounds and nested joins on GCC 14
- *(sym)* keep entry comparisons for join discovery in pointer scans
- *(verify)* check delayed source conditions before rejecting a loop path
- *(loops)* match peeled stores and retained field counters on entry to later loops
- *(loops)* recognize guarded iterations after a duplicated entry test
- *(loops)* pair shared exits between scans and marking loops and keep fixed-offset reads cheap
- *(loops)* check bounds on run lengths that reset to zero

### Performance

- *(certify)* reuse proofs after checking their reduced assumptions
- *(sym)* reuse the source alias when checking reads of exposed objects
- *(verify)* prove matching store sequences before reconstructing overlapping bytes

### Testing

- *(micropython)* align benchmark inputs and check for unverified functions and data
- exercise guarded callbacks, check Clang aliasing and allow linked division proofs to finish
- *(upy)* reject a doubled count across an inlined list walk

## [0.1.16](https://github.com/KarpelesLab/cverif/compare/v0.1.15...v0.1.16) - 2026-12-13

### Added

- *(discover)* disambiguate callback tables and revisit bounded matches after fallback
- *(bench)* build and verify MicroPython with Clang and GCC startup code
- *(loops)* prove inlined compiler passes with retained pointers and checked record copies
- *(loops)* track nullable pointers and descending signed indices across loop steps
- *(c)* use declared member offsets and loop bounds for exposed local tables
- *(loops)* prove parser dispatch with fixed frame locations and table cursors
- *(loops)* track reused zero counters and skip speculative loads through uninitialized pointers
- *(loops)* prove the MicroPython bytecode dispatcher within the default budget
- *(loops)* start large dispatch proofs at the outer loop and track signed operands
- *(joins)* follow Thumb and absolute jump tables when finding cut points
- *(loops)* a byte a callee fills in a loop is related to the low byte of the binary's frame word
- *(loops)* a local of up to 1024 bytes is tracked across a loop's cut point
- *(loops)* a count going down by a power of two from a size keeps the size's low bits in the relation

### Documentation

- report GCC and Clang MicroPython proof coverage and remaining dependencies
- *(discover)* record stripped MicroPython name accuracy and proof gains
- explain how call order and effective types affect pointer comparisons and loop proofs
- record MicroPython stripped firmware recovery and verification
- record all 643 MicroPython proofs and exact coverage under certification
- record the MicroPython code state proof and certified interpreter coverage
- record the MicroPython interpreter proof and its remaining dependencies
- refresh MicroPython Cortex-M4 coverage and explain the remaining bounds

### Fixed

- *(discover)* respect same-pass function boundaries and recognize forward tail calls
- *(memory)* separate call order from world snapshots for escaped locals
- *(aliasing)* account for replacement stores and reads of untyped storage
- *(discover)* leave conflicting bounded names out unless independently placed
- *(discover)* locate callers independently and keep the full trial’s call bindings
- *(discover)* check for equivalent callees before giving wrappers a unique name
- *(certify)* prove the value of a table byte before simplifying division
- *(c)* require whole record copies at the edges of exposed objects
- *(coverage)* recognize constant integer comparisons in feature guards
- *(verify)* follow the helper that could have changed a retained field in a loop
- *(c)* keep unexamined nested members as possible aliases at the depth limit
- *(c)* keep compatible records from other translation units reachable
- *(coverage)* handle Thumb jump tables inside a larger data range
- *(loops)* pair successive loops at their actual tests, including rotated loops
- *(c)* avoid wrapping the upper bound of a possible ROM read
- *(coverage)* count reachable words of absolute Thumb jump tables
- *(verify)* check stack reads against the objects exposed at the original return
- *(loops)* report the work limit when dispatch prefix search runs out of budget
- *(coverage)* exclude synthetic scope exits on goto from statement counts
- *(c)* end local lifetimes on jumps out of their scope

### Performance

- *(loops)* sample more paths across disjoint loops before steering
- *(memory)* limit speculative alias queries on paths with many access conditions
- *(joins)* reuse loop samples and prioritize well-covered join points
- *(loops)* retry saved inlined loops when proving segments at joins
- *(loops)* prioritize enclosing tests over speculative pointer chains
- *(loops)* prefer tied loop cuts that every machine cycle passes

### Testing

- *(memory)* cover pointers written through output arguments across read-only calls
- *(loops)* exercise deep operand and table mutations on concrete inputs
- *(loops)* reject skipped slot updates and incorrect pointer and alias assumptions
- *(loops)* reject a changed dereference after the loop
- *(joins)* prove paths after Thumb switch tables and reject misdirected entries

## [0.1.15](https://github.com/KarpelesLab/cverif/compare/v0.1.14...v0.1.15) - 2026-12-12

### Added

- *(c)* a result that not_sure answers decide says what would decide them
- *(loops)* a count the binary keeps going down to zero where the source counts up to a bound is bounded in the relation
- *(calls)* a call of a function of the program whose source writes nothing, made again over the same memory, is the first call's value
- *(loops)* a counted loop that reads or writes its element p[i] has n elements inside one object, not n - 1
- *(loops)* a local the source points to on one way into a loop is placed in the frame through the pointer the binary walks it with
- *(qualify)* newlib's strrchr, strchr called in a loop, is proved by its code against C11's contract
- *(qualify)* newlib's memchr for ARMv7E-M, a doubleword at a time with UADD8 and SEL, is proved by its code against C11's contract

### Documentation

- CMSIS 3 core headers, what decides not_sure answers, mrs apsr
- fix public Rustdoc links and instruction syntax

### Fixed

- *(discover)* a function whose attempts ran out before its callees were placed is tried once more when they all are
- *(loops)* retry with cut points at inner joins only for a step with too many paths
- *(loops)* also pair loops entered at their test from a prefix ending at their first jump back
- *(c)* the compilers' own <stddef.h> is read, and __TMS470__ names a compiler
- *(ct)* a check left out of date by the cap on rounds of callee checks is not established
- *(ct)* a constant-time claim kept under two readings of the build or source is one both readings' checks make
- *(readings)* a caller of a function read two ways is verified under both, also where the function is proved under both
- *(verify)* prove lexer loops across inlined calls
- *(verify)* prefer backward branch targets for loop joins
- *(verify)* split crowded loop proofs at inner joins
- *(verify)* retain all sampled locations for live locals at joins
- *(verify)* keep copies of inner loop joins together
- *(verify)* prove formatting loops over local digit buffers
- *(verify)* align rotated loop bodies during induction
- *(verify)* derive elided calls from their source return paths
- *(verify)* end the borrow of aggregate return storage
- *(verify)* retry the callee that may change a reused argument
- *(solver)* bound signed comparisons of unsigned remainders
- *(verify)* bound loop counts for shifted array indices
- *(verify)* retain fixed field displacements in loop relations
- *(verify)* relate inlined parameters to caller locals at loop cuts
- *(verify)* retain proved world-memory cells across loop cuts
- *(c)* infer bounded addition and subtraction in returns
- *(solver)* bound scaled remainders of unsigned quotients
- *(coverage)* recognize marked alignment after proved Thumb byte tables
- *(verify)* honor wall-clock limits in division proofs
- *(ci)* report test results as they finish
- *(ci)* return a failure status when timing tests fail
- *(cli)* validate inputs and preserve assembly and image coverage
- *(realign)* a function given a BOUNDED verdict where a local placed by rounding the stack pointer was passed to a call is verified for each value of the pointer's low bits
- *(protector)* the canary check before the sibling call that ends a function the source follows is the build's, where the guard changed while it ran
- *(verify)* a function proved from its callers' proofs names what they rest on
- *(ct)* a result made weaker under another reading of the build or source no longer keeps a constant-time claim
- *(joins)* a pure call's value or an old value an arrival refuted is dropped from the relation at a join, as in the induction
- *(cache)* a result resting on what stores elsewhere leave in a static is no hit once they change
- *(verify)* an attempt that stopped to name a callee to follow is never PROVED, whoever reads it
- *(recursion)* the attempt with the recursive call given the binary's value is no proof where it stopped to name a callee to follow
- *(aliasing)* only an `optimize` attribute, not an identifier of that name, keeps GCC's strict aliasing out of a unit

### Testing

- *(hww)* a work budget decides where the 64-bit division routine is proved
- *(upy)* the stripped image is given the core, compiler and options a user who knows the build gives
- *(thumb)* the floating-point space is not compared with the unit-less v7-M reference; its data-processing class is checked against the encoding tables
- let a work budget decide where division routines are proved
- *(library)* find the strrchr zero test in either newlib build
- *(asm)* a CMSIS 3 core header in the shape of core_sc000.h is proved, mutants are not
- *(joins)* a pure call's value refuted at a join cut is shown dropped by a binary the cuts can prove

## [0.1.14](https://github.com/KarpelesLab/cverif/compare/v0.1.13...v0.1.14) - 2026-12-10

### Added

- *(readings)* a strict ISO mode the command line gives cverif refutes, as a recorded one does, a reading under which a linked function would call a missing one
- *(qualify)* newlib's strchr, and its memchr for ARMv6-M and ARMv7-M, are proved by their code against C11's contracts
- *(verify)* a binary's strlen where the source searches for the terminator with strchr or strrchr is that search, the pointer s plus the length
- *(verify)* the pointer strchr, strrchr or memchr returns is null or a pointer into what was searched, so a store through it stays there
- *(verify)* compiler_builtins' signed 64-bit division is proved by its code ([#135](https://github.com/KarpelesLab/cverif/pull/135))
- *(verify)* exact values of 64-bit division steps that wrap where only their sum does not ([#135](https://github.com/KarpelesLab/cverif/pull/135))
- *(verify)* 64-bit division routines are proved by their code against the quotient and remainder ([#135](https://github.com/KarpelesLab/cverif/pull/135))
- *(verify)* a function declared with --caller-frame NAME:N (or the mark caller-frame=N) owns the N bytes above its entry stack pointer as its frame, and its result names the statement ([#142](https://github.com/KarpelesLab/cverif/pull/142))
- *(library)* strncpy is proved against a contract of its own ([#135](https://github.com/KarpelesLab/cverif/pull/135))
- *(library)* a word copy from a misaligned source, the last word shifted into the next, is proved ([#135](https://github.com/KarpelesLab/cverif/pull/135))

### Documentation

- *(how-it-works)* the pointer a search of the C library returns lies in what it searched

### Fixed

- *(verify)* the stack protector's check that ends a followed function is the build's meaning also where the source's path then goes on into a call that does not return
- *(ct)* a call that gives a helper no secrets no longer keeps it from assuming what the calls that do give them show ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(ct)* a helper only checked functions call is checked assuming what every call shows of its pointer arguments, so hmac_sha256_Final knows its context is not null ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(verify)* a call of a function the source itself calls on the path is compared as its call, never taken for a division routine
- *(thumb)* a stack pointer moved between two known numbers, on a machine started at one, is followed again
- *(verify)* the stack protector's check before a sibling call that ends the function is the build's meaning where the guard changed before that call
- *(ct)* the words a helper writes on every path are public after the call, in an uninitialised local context and where memory held a secret ([#74](https://github.com/KarpelesLab/cverif/pull/74))
- *(verify)* a binary's strchr on a local buffer whose bytes are known is the library's value, where the source computed the search itself
- *(qualify)* a division the binary leaves to a routine of any name is proved by the routine's code, and one that is only not proved is inconclusive, not a difference
- *(verify)* a difference in a string literal a not_sure answer decides no longer sends the prover down the callee, and an object met only in a followed callee makes the caller INCONCLUSIVE
- *(c)* a naked function a unit only declares, defined in another unit, no longer keeps the unit's statics observable
- *(bv)* a solver whose circuits outgrow the cap hands the next question to a fresh one instead of giving up on every question after
- *(stack)* accesses below the stack pointer are hazards, and differences under strict_stack, in every phase of a realigned frame
- *(veneers)* a stub that pushes and pops a scratch register is a stub again
- *(library)* a routine that tail-jumps to the one doing the work, and a loop counted by constants, are proved ([#135](https://github.com/KarpelesLab/cverif/pull/135))
- *(library)* a word-at-a-time memory routine is proved for aligned blocks, and what rests on it only where its calls pass them ([#134](https://github.com/KarpelesLab/cverif/pull/134))
- *(c)* the build's command line given to cverif settles what the source means where it says: -fwrapv, -fsingle-precision-constant, -ffp-contract= and -f[no-]strict-aliasing
- *(verify)* a function proved under one reading of an unrecorded build fact and bounded under the other is INCONCLUSIVE naming both, not BOUNDED naming neither
- *(c)* GCC's strict aliasing and __FILE_NAME__ follow each unit's own recorded producer
- *(stack)* a stack pointer moved in a function verified for one phase of its low bits is followed on the function's stack
- *(stack)* a call forgets stores at unknown places and ranges of unknown contents below the stack pointer
- *(stack)* bytes the stack pointer rises past are unknown once it comes back down over them

### Performance

- *(verify)* a 64-bit division routine that is not proved costs seconds, once per code ([#135](https://github.com/KarpelesLab/cverif/pull/135))
- *(verify)* following every callee after six callees followed one by one all left the binary at the same call gets a quarter of the budget
- *(sym)* a loop's stores through one pointer no longer make every brief question about it carry each store's read-only conditions

### Testing

- *(library)* compiler_builtins' signed 64-bit division is proved, and three more mutants of it are not ([#135](https://github.com/KarpelesLab/cverif/pull/135))
- *(library)* libgcc's 64-bit division has one verdict per code, and its mutants are not proved ([#135](https://github.com/KarpelesLab/cverif/pull/135))
- *(library)* compiler_builtins' 64-bit division is proved, and four mutants of it are not ([#135](https://github.com/KarpelesLab/cverif/pull/135))
- where a function may be BOUNDED, proved under one reading of an unrecorded option and BOUNDED under the other is accepted too
- *(falsealarm)* members is proved under GCC's recorded strict aliasing, and never by the standard alone, with -fno-strict-aliasing or without records
- *(library)* a pointer read as an int only after a call of a word routine does not make the call's block aligned
- *(upy)* strict_aliasing_as_compilers_implement_it accepts GCC's strict aliasing where the units record GCC at -Os or -O2
- the producer tests hold with a vendor's clang that records its command line

## [0.1.13](https://github.com/KarpelesLab/cverif/compare/v0.1.12...v0.1.13) - 2026-12-09

### Fixed

- *(c)* a function the front end cannot read keeps out of the unobservable statics only those it names, not every static of its unit
- *(qualify)* a routine is proved against its contract only where it returns
- *(c)* a vendor's clang producer ("Ubuntu clang version ...") counts in whether the build is hosted
- *(verify)* a pure library call the binary leaves out is no point where the program may stop
- *(c)* an unsuffixed floating constant is a float where the image records -fsingle-precision-constant
- *(thumb)* a stack pointer whose low bits its form shows are zero is aligned without the solver, and an undecided one is inconclusive
- *(loops)* a frame cell below the loop head's stack pointer that a callee left a stack address in no longer stops the induction

### Testing

- *(joins)* em_label is not_sure where GCC keeps a byte of the struct em across a store through a struct scope
- *(asm)* the corpus is read with the headers the compiler searched, as a build's include paths give them

## [0.1.12](https://github.com/KarpelesLab/cverif/compare/v0.1.11...v0.1.12) - 2026-12-09

### Added

- *(library)* libgcc's bit counts (popcount, parity, ffs, clrsb, 64-bit clz and ctz) are proved against the built-ins they compute, and their callers with them
- *(qualify)* newlib's memcpy, memmove, memset and strlen for ARMv6-M, ARMv7-M, ARMv7E-M and ARMv8-M Mainline are proved against their contracts, and the outcome is cached per image
- *(thumb)* the DSP extension's parallel additions and subtractions (SADD8 ... USUB8) and SEL are decoded and executed, with the GE flags
- *(cli)* --progress writes a line as each function's verification starts and ends, so a stopped run keeps what it established
- *(thumb)* BLXNS, VLSTM / VLLDM and MSR APSR_nzcvq are executed as the architecture has them

### Fixed

- *(ct)* a register that carries no parameter of a callee is not an argument, and the callee is checked with it secret where the caller left a secret there
- *(ct)* a secret a caller left at a fixed address is secret for its callee there only, every other global public
- *(c)* a sanitizer feature query is 0 where the image's recorded options name no -fsanitize
- *(c)* where cverif reads its own stand-in for a standard header, the implementation's names the real one may define (__NEWLIB__, __GLIBC__...) are not_sure
- *(c)* a scalar store through a pointer reaches a declared object only at a member it may be read with
- *(c)* of -ffreestanding and -fhosted recorded for a unit the last one decides whether it is hosted
- *(verify)* the compilers' aliasing rule beyond ISO C and GCC's object size limit are no longer assumed
- *(c)* predefined constants only the compiler decides are not_sure, wchar_t is as wide as the build attributes say, and cverif's own stdint.h and stddef.h take their types from the predefined macros
- *(c)* the types behind int32_t, size_t and the like are what the image's debug information records, and a source read with other types is not proved
- *(c)* a reading is refuted by a missing callee only where the standard, not a table of what compilers know, says the call must be made
- *(verify)* what the image does not record of the build is verified both ways: signed overflow, strict aliasing and contraction
- *(verify)* a GNU C nested function GCC keeps out of line is followed at its call, with the enclosing frame in the static chain, and checked against the body the source runs in place
- *(verify)* undefined behaviour after a call or a volatile access no longer excuses what the binary does before it
- *(loops)* an access that may be misaligned no longer changes which paths the samples and the bounded search run, so Cortex-M0 loops are proved again
- *(sat)* a solve the wall clock stopped is recorded with the count of conflicts it stopped at, and a replay stops there
- *(verify)* in a constant-time run, the 32-bit division routines are proved by their steps as in any other, so a function that divides public operands is no longer left unproved
- *(verify)* a difference under one reading of a not_sure query, the other undecided, is INCONCLUSIVE naming both, not MISMATCH
- *(thumb)* BLXNS on a core older than ARMv8-M is the unpredictable BLX it encodes there, refused rather than taken for a trap; the v7-M reference no longer compares it
- *(library)* __popcountsi2 is proved against __builtin_popcount, so that its callers are PROVED
- *(test)* a result resting on 64-bit division, the multiplication of cores without a long multiply or soft-float arithmetic is expected not PROVED, never different
- *(test)* the division routine with two names divides, and is proved to, so that its callers are PROVED
- *(image)* the slots of an object's undefined symbols lie past every section it places, so that its sections can be placed a second time
- *(verify)* a switch dispatcher the program defines itself is followed as code at the call's target, not reported as missing
- *(term)* a chain of tests of one term against constants is kept in order only while short, and terms are capped at every one built: a function that reaches the cap is BOUNDED (memory limit)
- *(verify)* a memcpy call is matched to the source's copy from a pointer an unfollowed callee wrote
- *(verify)* the stack protector's check that ends a function the source follows (GCC's f.part.0 piece) is the build's meaning where the guard changed while that function ran
- *(c)* a function-local static whose peers of the same name were discarded with their functions (--gc-sections) is placed by its own function's code
- *(thumb)* a halfword or word access the source does not promise aligned may fault, and the function is not proved
- *(verify)* no result rests on a run-time routine's name: division, the non-secure call and the float comparisons are proved by their code, and what rests on an unproved routine is not PROVED
- *(library)* bzero and explicit_bzero are proved against what they do, and the thunk test no longer rests on a branch the assembler misencodes
- *(c)* a string literal is the program's own copy of its bytes, where its code forms its address, never another program's image linked in as a blob; an svc's pointer argument may be to any such copy
- *(verify)* a relocatable object is verified with its sections placed twice: a constant no relocation computes is not taken for a symbol's address
- *(test)* a test building ARM objects skips where the GNU ARM tools and libgcc it links them with are absent (the macOS and Windows runners), clang's builds too
- *(test)* a freestanding dotted_join is expected PROVED where its code is that of a call of an unknown function (GCC 14), INCONCLUSIVE where it keeps the length across the copy (GCC 16)
- *(test)* the random-program corpus accepts an unproved verdict of a linked run-time library routine (libgcc's M0 division and lmul), never a difference
- *(asm)* a parenthesised macro argument, a name used before its `.set`, and `movw`/`movt` of `:lower16:`/`:upper16:` are read as GNU as reads them

### Testing

- test builds record their options and the tests read them from the image; results that rested on an assumption no longer made are expected unproved
- *(verify)* a difference under one reading of the source where another is not decided is not_sure, not a MISMATCH
- *(bodies)* b_neg_div rests on libgcc's 64-bit division, which no contract is proved against: INCONCLUSIVE naming the routine, not PROVED
- *(qemu_diff)* the executor is told the Mainline boards perform misaligned LDR / STR, as QEMU's CCR.UNALIGN_TRP (clear at reset) has them
- *(perf)* the term cap's BOUNDED result is "memory limit" where the cap is met as a term is built (512e28ad), "term limit" between steps
- *(c)* __FILE__ through an absolute file name under -ffile-prefix-map in a compilation database, and the __FILE_NAME__ fallback it feeds

## [0.1.11](https://github.com/KarpelesLab/cverif/compare/v0.1.10...v0.1.11) - 2026-12-08

### Fixed

- *(c)* `aligned` on a typedef gives the type that alignment, lower or higher; only a scalar or pointer typedef's is refused, where it is named
- *(verify)* a difference next to a freestanding program's call of a C library function is shown only if it stands with what the library promises
- *(c)* a table only declared `extern const` cannot be stored to, wherever it lies: a pointer the source stores through does not point into it
- *(ct)* a value the path fixes past a branch on a secret is public there, and a callee given it is checked so
- *(api)* c::exec::UNLINKED_LIBRARY_MEANING is kept, deprecated and false, for the API of 0.1.10
- *(verify)* the stack protector a unit's recorded options ask for is part of what its source means; nothing is assumed of __stack_chk_guard
- *(ct)* every violation of a long function is listed, and a list cut short says so
- *(verify)* a library routine's meaning rests only on its code, proved against the contract; a call that reaches no code is a call of an external function
- *(ct)* a helper that stores secrets behind a pointer makes secret only the words it may store them in, and a helper checked for its caller's memory keeps the public words across its calls and loops
- *(c)* what only the compiler knows is not_sure: every feature query, and the macros only its tables decide, are read both ways, per function

## [0.1.10](https://github.com/KarpelesLab/cverif/compare/v0.1.9...v0.1.10) - 2026-12-08

### Fixed

- *(c)* a static is placed by what the image's bytes show, not by its file's base name: two units named usb.c no longer leave another unit's static unplaced
- *(verify)* a library routine's meaning rests on its code in the image, and is named where the code is not there
- *(verify)* a fortified library call runs the routine's code instead of being taken for the plain call by its name
- *(verify)* libgcc's switch dispatchers are followed as code, not modelled by their names
- *(c)* a unit with a feature query cverif's tables do not answer is verified under both answers; the ARM built-ins are in the tables
- *(c)* a query of a built-in cverif models with a macro of its own (__has_builtin(__builtin_add_overflow)) is answered as the compiler answers it
- *(joins)* the paths sampled to choose cut points take a bounded number of steps in all, so a function whose samples build nothing new is no longer stopped only by the clock

### Performance

- *(ranges)* a constraint's canonical form is made once with the constraint, not in every list of assumptions it is read in
- *(sym)* the equalities of the assumed conditions are read once per list of conditions, not at every question
- *(sat)* a sweep walks only the watch lists of the clauses deleted since the last one, not every list
- *(sym)* the walks that count a goal's terms and loads reuse one table
- *(term)* the one-bit constants are made once and kept, not looked up in the table at every use
- *(ranges)* the states of the last 16 lists of assumptions are kept, not 4, as one question asks under several lists in turn
- *(thumb)* the machine checks that it executes code once per span of code, not by a walk over every literal pool at every instruction
- *(sat)* clause minimisation remembers the literals it found not implied, so that later walks stop at them

## [0.1.9](https://github.com/KarpelesLab/cverif/compare/v0.1.8...v0.1.9) - 2026-12-08

### Added

- *(loops)* a loop of the source that the binary splits into several sharing code gets a cut point per place the binary's iteration ends
- *(ct)* every violation of a constant-time claim is reported, not only the first
- *(c)* GNU C nested functions that are only called run their body in place on the enclosing function's objects
- *(library)* a loop GCC makes a call of strlen or memset is that call, where the binary of the function makes it
- *(c)* a GNU statement expression may contain control flow: its statements are placed in the control-flow graph where the expression is evaluated, its value that of its last expression statement
- *(c)* C23 attribute specifier sequences are read: [[fallthrough]] and the attributes that change nothing the program does are dropped, [[gnu::...]] means what __attribute__ does, an unknown one is unsupported
- *(loops)* a register may hold the value a pure library call has in the source's state, across a loop head
- *(loops)* an 8- or 16-bit variable may be the low bits of a register, and a byte the path pins to 0 or 1 a constant, in a loop relation
- *(sat)* a broken solver state found by conflict analysis is described in full, and the calls that led to it can be recorded and replayed
- *(inputs)* a static function every caller of which passes an object's address is verified for non-null pointers
- *(c)* a volatile 64-bit integer is accessed as two word events, made one right after the other in either order
- *(loops)* an int counter going up from a constant that is not negative is guessed to stay below 2^31
- *(loops)* a pointer the binary walks as a base and a counter is guessed to be their sum
- *(c)* the address of a member reached through an integer cast to a pointer (`&PERIPH->REG`) is a constant
- *(loops)* the plans of a whole path the budget ran out before are tried after the attempt resumed fails
- *(loops)* a bool kept as the low bit of a word, and which of two constants a variable holds by a test of the inputs, are guessed at loop heads
- *(loops)* a register may hold two narrow source variables side by side, or a byte the source holds as a bool
- *(loops)* a variable set to one of two constants before a loop is guessed to hold one of them at the loop head
- *(loops)* a loop the binary splits into a skipping loop inside another is paired with the skipping loop's head, which every cycle passes

### Fixed

- *(c)* only an explicit -fno-strict-aliasing takes the effective-type rules away, and clang's __ARM_FEATURE_LDREX for any ARMv8-M is not known
- *(c)* a unit's -fwrapv, -fsigned-char and -fno-strict-aliasing are read as recorded or given, and -ftrapv, -fwrapv-pointer, -fno-strict-overflow and -fno-delete-null-pointer-checks refuse it
- *(c)* clang's __ARM_FEATURE_LDREX for ARMv8-M Baseline is not known, as its releases define it differently
- *(c)* a local static only passed or returned is the one whose address its function passes or returns, before any other address it forms
- *(c)* of a build whose options the image does not record, an #if that depends on __OPTIMIZE__, __STDC_VERSION__, __STRICT_ANSI__ and the like refuses the unit; --options gives them, and the core's macros are the compiler's
- *(ct)* call_body and begin_step keep their parameters and are deprecated; the forms that take the public words and the arrivals' secrets are call_body_public and begin_step_from
- *(library)* a string copy, concatenation or formatting call into global memory keeps what lies outside the range it writes
- *(c)* a string literal in parentheses initialises a character array as the bare literal does
- *(c)* a UTF-8 byte-order mark at the start of a source file or header is skipped, as GCC and clang skip it
- *(library)* a long memset, memcpy or memmove next to a local cleared for its initialiser is proved, in time linear in its length, and what a long fill leaves is known after it
- *(c)* a local static of a name several functions of a unit use is the one whose address its function's code forms, when it only passes or returns that address
- *(c)* an element of an array that is a member of a structure, accessed through a subscript, lies within that array
- *(c)* conditional directives among a function-like macro's arguments belong to the conditionals around the call, as GCC and clang process them
- *(c)* of a compiler the image does not identify, an #if that depends on __GNUC__, __clang__ and the like refuses the unit, as does a __has_include of a header cverif does not find; --compiler and --include-paths-complete name what to assume
- *(loops)* a pure call the binary leaves out of the first round of a loop, testing what decides its result instead, is not compared with the binary's first call after the round's stores
- *(c)* a static array of which clang keeps only the elements the unit accesses at constant indices (`args.0`) is bound element by element
- *(c)* an access to an _Atomic object other than by an atomic built-in is UNSUPPORTED, and an atomic structure the compilers lay out differently refuses the unit
- *(c)* __has_builtin, __has_attribute, __has_feature and the like are answered as the compiler of the image answers them, and a query cverif cannot answer refuses the unit
- *(asm)* the section's literal pool after a routine that runs on into it is the source's
- *(c)* every GNU attribute is read by name: those that change what the program means and that the model does not represent (`mode`, `cleanup`, `vector_size`, `scalar_storage_order`, an object's `alias`, ...) and unknown ones are refused, `packed` on a member packs it, and a `used` function is verified for every argument
- *(loops)* a fact at a cut point holds where evaluating it assumes only what the path implies
- *(c)* a static its unit only stores to, never reads and whose address it never takes is unobservable: its stores are not compared where a linked image does not contain it
- *(c)* a designator reaches a bit-field through its structure, the initializers after a designation continue in the member it reaches into, and a braced initializer of a member replaces what came before
- *(library)* GCC's fill of an uninitialised local under -ftrivial-auto-var-init is a call of memset before the source's own memset
- *(c)* `cmse_nonsecure_call` in the declaration of a typedef, object or type name of a function pointer applies to the function type pointed to
- no result depends on the order of a hashed map, and every environment variable that changes a result is in the cache key
- *(verify)* a result the wall clock may have decided says `time limit`, wherever the clock struck
- *(c)* an object is in scope in its own initializer, and elements assigned their own value there are the same initialization in every order
- *(fp)* copysign is the IEEE operation whether the binary calls it or has it inline, and newlib's signbit, isinf, isnan, isfinite, INFINITY and NAN built-ins are known
- *(library)* a local cleared by its initialiser with a call of memset is paired with that call, before the source's own memset
- *(library)* a freestanding unit's call of abs, labs or llabs is the absolute value, resting on the image's routine
- *(memory)* a pointer formed by pointer arithmetic is null exactly when its operand is
- *(calls)* a function whose parameter types are not the pointer's is no target of a call through it, and a store into a string literal is undefined
- *(volatile)* an ordinary access to an object also stored to through a volatile lvalue is an ordinary access
- *(library)* a string copy, concatenation or formatting call into a local leaves global memory as it was
- *(ct)* a segment from a join's cut point is checked as a loop step is, with its unknowns and its arrivals' secrets
- *(ct)* a loop step takes as secret what was secret at every arrival at the loop head, not only at the entry
- *(loops)* a base-and-counter sum is guessed at an arrival only for a counter that moved from a constant
- *(verify)* a missing volatile access is a difference only with an input where the binary's unmatched accesses are elsewhere
- *(c)* a constant table of pointers to volatile registers is not itself a volatile object
- *(loops)* an attempt with too many paths through a loop body is followed at once by the stage that cuts at path prefixes, and no one plan's attempt takes the budget of the plans after it
- *(c)* a strcmp, strlen or memcmp on literals that the source folded is the same computation where the binary calls it before another call
- *(c)* a memcpy, memmove or memset whose range would leave the local its pointer points into is undefined, not a counterexample
- *(ct)* a callee checked for its caller's secrets finds secret only the bytes its caller holds as secret
- *(ct)* a static function of a header several units include is checked for its callers' secrets in the unit that keeps it out of line
- *(library)* a store kept across a memcpy or memset into the world that cannot reach it
- *(library)* a pure call the binary makes again is the earlier value also where the source's next call is to the same function
- *(image)* a call to an assembly routine whose label has no type is compared as a call, and the routine is verified
- *(sym)* calls through pointers returning different types on different paths no longer share one result
- *(loops)* a pointer to a local paired again with the register that holds it ties every source copy of the pointer, not the first alone
- *(loops)* a loop's cut point added while an attempt runs assumes what the size limit of objects says about the loop, as the plans' cut points do
- *(loops)* the orders of evaluation a failed attempt turned round on its steps' differences no longer carry over to the next attempt and the exploration after the induction
- *(workprof)* a callee verified, or a run with a context of its own, in the same thread no longer resets or skews the caller's profile
- *(loops)* a jump backwards from code on no cycle to code on no cycle no longer ends a path prefix
- *(loops)* loops gcc -O2 enters one from the exit of the other, storing a value the test that left it forced, are proved
- *(calls)* a call through a linker veneer is compared as a call of its target when the callee has loops
- *(loops)* loops one after the other that count to the same bound are all gone round by the path explored
- *(exec)* a store through a pointer misses an object the source only declares const, however many pieces read-only memory is in
- *(keeps)* a callee's loops and calls are taken into account when what it leaves in caller-saved registers is proved
- *(order)* a step path on which the binary leaves the function where the source goes round again is explored again in the other order of evaluation

### Other

- a shift right of a sum whose top bits are known zero is the same term as its quotient by the power of two

### Performance

- *(term)* a bounded sum divided by a power of two is the same term as its shift right, so the machine's `lsr` and the source's `/ 4` need no question
- *(term)* a shift right of a sum whose top bits are known zero is the same term as its quotient by the power of two, so the machine's `lsr` and the source's `/ 4` of a bounded size need no question to be equal
- *(loops)* an attempt whose step differs inside a segment, in a round that only drops facts, fails at once
- *(c)* the bytes of a string literal the binary does not hold are read from the literal where a read reaches them, not stored up front
- *(sym)* a store's conditions for missing each read-only object are asked of the solver only once a counterexample breaks one
- *(bv)* a focused query's model is read and refined on the inputs of its own circuits, not on every input blasted in the function
- *(sym)* a store drops the older writes it covers by comparing linear forms, without building the difference with every entry of the log
- *(thumb)* whether a computed call's target is in the code is first asked of the span of all code segments, not built as a test per segment
- *(thumb)* on a core without a floating-point unit, with soft-float calls, the floating-point state is constants, not twenty unknowns made at every call
- *(loops)* the plans of the steered and the blind path round the loops are both tried, ranked by their pairings
- *(loops)* the samples of a function share one solver, which answers again what an earlier sample asked
- *(bv)* every query is decided in the function's solver, which keeps what it learnt, instead of in a throw-away solver of its own
- *(keeps)* what a routine leaves in caller-saved registers is worked out once per image, not again at every call to it
- *(term)* evaluation leaves constant operands out of its table, substitution and the candidate search reuse their buffers, and a recycled prover keeps the range reasoning's tables
- *(loops)* the depth of a function's frame is read off its code once per job, not at every arrival of a cut
- *(sym)* a question looks its conditions up in a copy of the compilers' model with the fast hasher, and the tables of its equalities and substitutions are kept for the next one
- *(joins)* a local byte one way of a merged region writes and the other leaves uninitialised is compared at a call only on the way that wrote it
- *(thumb)* the ways of a branch through a region without cycles are merged as a whole
- *(term)* a choice on tests of one term against constants comes out the same in whatever order its cases were added
- *(bv)* a goal the solver proved from some of a question's assumptions is proved again without it
- *(bv)* a load of read-only memory at an address the path's facts fix is read as the image's bytes
- *(loops)* an attempt that ran out of budget is resumed with the allowance the loops had to begin with
- *(loops)* a value compared along an explored path is compared with what the path's facts say of one-bit terms put in
- *(bv)* models of facts about products are found from candidates, changed one input at a time over every binade or pinned on the inputs the question does not mention
- *(bv)* a quotient by a variable is the restoring division circuit, whose remainder gives the product of quotient and divisor, and a 64-bit product of words takes its low half from their 32-bit product
- *(term)* a signed division by a power of two is written as compilers compute it, a shift of the dividend biased where negative, and 0 divided by anything is 0
- *(thumb)* the ways of a computed jump or table branch that meet again are merged
- *(c)* the cases of a switch that meet again after it are merged into a choice on its value

### Testing

- *(hww)* the atomic-qualified test lets clang compile the member access it is about, which some releases reject by default
- *(hww)* the write-only static test skips where there is no arm-none-eabi-gcc to link with, as on the macOS and Windows runners
- *(hww)* the volatile mutants find their instructions in GCC 14's code as in GCC 16's
- *(hww)* the fitted static function also names that its array argument is an object's address
- *(determinism)* each compile writes its own object, so tests running in parallel never read one another's half-written file
- *(upy)* the MicroPython floor is 626 proved functions
- *(upy)* the MicroPython floor is 625 proved functions

## [0.1.8](https://github.com/KarpelesLab/cverif/compare/v0.1.7...v0.1.8) - 2026-12-07

### Added

- *(loops)* a register reloaded after a store through a pointer into its structure is related to the member, a location pinned to a variable's constant on the path explored is guessed equal to it, and a byte that may land in a held cell is compared there
- *(loops)* of the pairings of a loop's cut point, those that put the binary's arrival before or after a decision of the source's iteration on the path explored come after the others
- *(calls)* a caller that calls a piece of a function past the function's entry test calls that function
- *(loops)* the pieces GCC splits a function into are its code, a loop entered at its test at the bottom is also cut at the source's test, and a bit-field read is an expression a register may hold
- *(calls)* the program's own memcmp (or another C library name the compiler knows writes nothing) whose source writes no memory leaves memory as it was in callers of any unit
- *(loops)* an alloca block whose place at a loop head is the same term at every arrival is aligned at the start of the step, as every arrival shows
- *(c)* a scalar local handed to external code is aligned as its type requires, so a word read through a pointer that may land in it is one word, not four bytes
- *(loops)* a frame cell whose value is a choice between non-addresses, decided by a comparison with a local's address, needs no relation at a loop head
- *(inputs)* objects of a raw image that may change have unknown contents at function entry, and --unknown declares such a range
- *(verify)* calls of ARM Compiler 5's Thumb-1 switch helpers (__ARM_common_switch8 and siblings) are followed and their code executed on the caller's path
- *(loops)* a register may hold a narrower source variable zero-extended where the two are equal as values, not terms
- *(calls)* a callee of the caller's unit whose source writes no memory leaves memory as it was
- *(loops)* a counted loop whose body branches is bounded by the size of the object it walks
- *(loops)* a flag word that only has constant bits set has no other bit, a fact of the loop relation
- *(loops)* a loop head's relation may leave free the cells of memory the binary stores late, and a machine location may hold a value of memory less a variable
- *(conventions)* an internal function clang calls with its constant arguments dropped is proved as called from its callers, and a parameter it never uses is not compared at its calls
- *(loops)* a loop the explored path misses is cut from a path that goes round it, and an attempt's first rounds stop where their outcome is settled
- *(loops)* a machine location may hold a scaled value of an expression the source reads from memory, and conditions on memory at entry-register addresses are carried
- *(memory)* an access through a pointer obtained after a local's address was given away misses the local where it lies further from the pointer than the local is long, or the pointer designates a structure the local cannot hold
- *(calls)* a callee whose source returns one of a few values gives one of them where its call is compared as a call, as the caller's compiler may have assumed
- *(loops)* segments of a loop with jump-threaded copies of its head end where the binary has made the source's decisions
- *(loops)* a register that holds another constant at each of two arrivals is guessed to be the source's expression of those values
- *(loops)* a counter is guessed to stay at most a bound computed from two unsigned variables
- *(loops)* a state variable is guessed not to take the values of its range it is neither given nor reflected to
- *(loops)* copies of a loop head entered by jumps get a cut point per way in, placed where the binary has made the iteration's tests
- *(loops)* a loop relation may say that two locations add up to a third, or hold two values in either order
- *(loops)* a copy of a loop head may count only the arrivals by the binary's own loop test
- *(c)* a compound literal outside functions is an unnamed static object, compared like a declared one

### Fixed

- *(inputs)* an object no image holds is not compared when it is zero-initialised or the image describes no RAM, even where parts of a raw image may change
- *(loops)* a loop cut while an attempt runs is cut first at a block every cycle of it goes through, not at one side of a test in its body
- *(inputs)* a modifiable static in read-only memory of a raw image keeps the image's contents
- *(order)* in `f(...)->v = p->t[i].v` the source may read `p->t` before the call and the value after it, as C allows and the compilers do
- *(c)* memory read through a pointer whose constant offset falls in a constant object is read after calls like any other
- *(loops)* a loop counts as gone round twice on an explored path by three arrivals at its head only within one stay in it
- *(calls)* the program's own strcmp on two string literals is a constant also where its calls are compared as calls
- *(verify)* a call difference the induction meets on a path from the entry names the callee to follow at once
- *(loops)* a binary test the path already implies is no new condition when looking for a loop head's copy
- *(loops)* a pairing the explored path reaches only once is tried after those it reaches twice
- *(c)* a call whose value is stored through a pointer held in a local is one a step inside the callee resumes
- *(loops)* a loop whose test calls a helper the binary has inline is cut in the helper's loop first
- *(joins)* where the two sides part on an address the source read back, the local is placed where the binary's memory says
- *(loops)* a flag given truth values, `q = !q`, is guessed to stay 0 or 1
- *(stubs)* a call through a long-branch veneer to a secure gateway of another image is a call to the gateway's function
- *(c)* a call through a `cmse_nonsecure_call` pointer is the binary's call through __gnu_cmse_nonsecure_call to r4
- *(c)* `__ARM_FEATURE_CMSE` is predefined as GCC does: 1 on an ARMv8-M core, 3 for a unit built with -mcmse
- *(aliasing)* a store of another scalar type changes a character member of a structure only where a member of its type covers it
- *(loops)* the loops inside another choose their cut points first
- *(loops)* a frame cell after the saved registers is still asked whether it holds a source variable
- *(c)* a compound literal in a function lives until its block ends, and memcmp keeps no pointer it is given
- *(c)* `int *volatile p` declares a volatile pointer, so a binary that keeps it in a register across a call that may return twice is not proved
- *(joins)* a flag word the binary has yet to set a bit in is related on its other bits at cut points
- *(inputs)* an internal function whose callers test the argument against zero first is verified for nonzero values
- *(c)* a memcpy into an alloca block or a variable-length array leaves the caller's other locals as they were
- *(c)* a pointer formed with a count that has a sign stays in its object, and `p + (int)u` is a step back
- *(loops)* a loop head the binary reaches after a store into an alloca block is paired with the source's block after that store
- *(joins)* a buffer the source writes in part, a pointer reset to a local and a character kept as its low byte are related at cut points
- *(term)* an address rounded down to 8 bytes from a sum of parts is the stack address it rounds
- *(loops)* a length pinned to zero, sums of variables that do not move and an index's parity are related across the loop
- *(loops)* a flag the path pins in a low register or a late frame cell is guessed to be the source's
- *(volatile)* a volatile bit-field stored as GCC narrows it is proved under a named assumption
- *(data)* label addresses in a static table are listed as not verified, not compared as 0
- *(asm)* inline assembly may branch through a table of its text and give data by label differences
- *(loops)* a loop of a callee whose value is added to a local can be cut
- *(loops)* the obstacle a function without a loop is reported with is what stopped it, and the first failed comparison of a call is named
- *(c)* the designator of a call through a pointer may be evaluated before the arguments, and an aligned read inside an exposed local ignores what lies past its end
- *(library)* a hosted program's own strlen is the library's to its callers, so a value kept across the call is proved
- *(loops)* a copy of a loop head the binary reaches by branches of its own after the source is back at its head gets its cut point
- *(loops)* loops that hand locals to callees, go round once, or keep a bound or a 64-bit value apart are proved
- *(loops)* a loop of a callee whose value is the argument of another call can be cut, and constant-argument calls no longer crowd out the others
- *(thumb)* a branch to the pointer the source calls through is that call, without a split per entry of a table among the code

### Other

- a path round a loop without a cut point is explored to the depth limit again, not stopped at its third arrival
- a read of a small read-only table at a bounded index is a load again, not the choice among its entries

### Performance

- *(sat)* unassigning a variable writes one byte, a variable's activity and heap positions share a slot, propagation moves watchers straight to their new lists, and a clause of up to three literals is added without a buffer
- *(sym)* a function without a loop keeps the choice where a store through a pointer of unknown target may land, instead of splitting the path
- *(verify)* what a function's calls and frame read of the program is computed once per function, a read of never-written memory finds read-only data by binary search, and question lists are sized up front
- *(bv)* read-only bytes are looked up in an index instead of a walk over every section, cone walks mark terms in a stamp table, and assumptions are blasted without copying their bits
- *(ranges)* sets of one or two intervals and differences of linear terms are made without allocating, and a substitution leaves untouched terms borrowed
- *(term)* const_diff merges the stored linear forms without copying them, a sum found interned is not boxed, sums reuse one buffer, and substitution copies only the nodes it rebuilds
- *(sat)* a watch list is 32 bytes on a 32-byte boundary, and a recycled solver hands its lists' buffers to the lists that outgrow their inline room
- *(cache)* functions are started in the order of how long they took in the last cached run
- *(cache)* a cache key no longer formats the whole source closure, and the library contracts are kept in the cache and settled apart from the functions
- *(sym)* a choice whose condition the path's plain facts settle is made in the questions asked about it
- *(verify)* the return value is compared without a probe for a second value first
- *(sat)* a model moved along a symbol to where a goal on a linear term fails is tried before the solver
- *(c)* a shift by a computed amount is by its low byte, and a mask of a sign-extended byte that keeps no sign copy is one of the zero-extended byte
- *(sym)* an object's address that an equality of a longer sum gives as the binary's frame address is put in the goal
- *(loops)* a path of a step or base case that goes round a loop without a cut point a third time stops there, as at the depth limit
- *(loops)* the values read to set up a cut point stop when the budget runs out
- *(loops)* an induction that meets a path from the entry on which the two sides call different functions stops there
- *(c)* conditionals whose sides access memory through a pointer on one side only are merged
- *(loops)* an arrival does not ask again for a candidate the round has refuted already
- *(loops)* the blind search for a path round the loops has an eighth of what is left before the steered paths, not half
- *(thumb)* a read of a small table of read-only memory at an index the term bounds is the choice among its entries
- *(loops)* a path of a step or base case that goes round a loop without a cut point a third time stops there, as at the depth limit

### Testing

- *(raw_data)* the address-zero mutant finds the reload whichever of r4 and r5 GCC keeps the pointer in
- *(upy)* the MicroPython floor is 623 proved functions
- *(loops)* a strchr mutant that strstr calls instead of having inline leaves strstr proved only modulo the mismatched strchr
- *(upy)* the MicroPython floor is 622 proved functions
- *(sat)* budgets, deadlines, focus and reused memory interleaved at random never break conflict analysis
- *(upy)* the MicroPython floor is 618 proved functions
- *(loops)* a map lookup with a linear search and a probe loop wrapping by a size in memory is proved, its mutants are not
- *(upy)* the MicroPython floor is 616 proved functions
- *(loops)* a jump-threaded quote scanner, proved at -Os, its mutants rejected everywhere
- *(loops)* a worklist around two loops and half a length kept in the frame are proved, and their mutants are not

## [0.1.7](https://github.com/KarpelesLab/cverif/compare/v0.1.6...v0.1.7) - 2026-12-06

### Added

- *(ct)* memory reached through a pointer loaded from memory can be declared public
- *(ct)* the value a helper returns is public when its own check finds it independent of the secrets it is given
- *(library)* sprintf and snprintf of a string copied as strcpy, and string constants copied or formatted alone, are followed
- *(library)* calls of pure library functions over unchanged memory may be made in either order
- *(ct)* the members declared public of a local object a call was given stay public after it
- *(ct)* PUBLIC (--public) declares memory that never holds a secret, and claims that rest on it say so
- *(stack)* a local aligned beyond the stack's 8 bytes, placed by rounding a stack address down, is the source's local for every stack pointer
- *(library)* what the C standard says of a pure library call's result is known, and a binary that folds the call away is followed
- *(asm)* long multiplies and bit-field instructions are read in assembly sources

### Fixed

- *(library)* the character argument of memset, memchr, strchr and strrchr is compared on the byte the function converts it to
- *(library)* a freestanding program's memcpy, memmove and memset return their destination, as an assumption the results name
- *(joins)* a local found visible to external code at an arrival no longer leaves refutations of candidates it replaced
- *(ct)* a helper that stores secrets through a pointer given memory its caller declares public is a violation
- *(library)* bytes a memcpy, memset or strncpy into a local overwrites unread are not compared at the call
- *(ct)* a call that stores secrets through a pointer to a local object leaves the rest of memory public
- *(ct)* the stack protector's call to __stack_chk_fail is one into a function that does not return
- *(ct)* wiping functions are memset, and bytes memcpy copies out of memory that holds secrets are secret
- *(memory)* a copy into memory of the world misses statics whose address is never taken, locals it cannot point into, and no object wraps around the end of the address space
- *(literals)* a string literal is not located inside a longer literal that goes on after its terminator
- *(inputs)* a global is never bound to a local symbol the image records for another source's file
- *(verify)* a function that shares a name with one that is not proved is never counted as resting only on proved functions
- *(frontend)* an anonymous union member takes one initializer of a positional initializer, as in GCC
- *(asm)* an immediate GNU as encodes in the opposite instruction, and `. = . + n`, are read as GNU as does

### Testing

- *(joins)* the #41 regression test reads its assembly with LF line endings, as Windows checkouts have CRLF
- *(frontend)* a const object declared extern first, read in a writable object's initializer, and TO_CHAR-style subscripts, as OneKey's sources
- *(frontend)* enumerations of 64-bit L constants above 2^63, as KeepKey's eos.h

## [0.1.6](https://github.com/KarpelesLab/cverif/compare/v0.1.5...v0.1.6) - 2026-12-06

### Added

- *(loops)* what the code before a loop tested or assumed of the inputs holds in every round
- *(loops)* a register may hold a value the source computes with a division or shift by a constant
- *(loops)* a store through a parameter indexed by a loop's counter is in the parameter's object, and a pointer stepping down to an array's base is related to the counter
- *(float)* a product fused with the sum it is an operand of is one of the source's evaluations where the build allows contraction
- *(calls)* a call of a function folded into one with the same definition is the call the source makes
- *(library)* a call of a pure library function leaves memory as it was, so a value loaded before strlen may be used after it
- *(asm)* immediates written as expressions are evaluated as GNU as does
- *(thumb)* ARMv8-M load-acquire / store-release and the stack limit registers are decoded and executed

### Documentation

- *(limits)* a library memcpy or memset into a local no longer changes global memory

### Fixed

- *(thumb)* the ARMv8-M requirement is the last variant of Need, so the others keep their discriminants
- *(library)* a call matched with the source's call of the same name no longer asks the solver for its length
- *(loops)* the start state of a step is built without the facts of the last path explored
- *(memory)* a store through a pointer may land in a writable section between two read-only ones
- *(ct)* stores into memory the caller treats as secret, constants in flash and error paths into a noreturn handler are no longer violations
- *(volatile)* a register whose address a comparison on the path fixed is the source's access where the binary uses the constant
- *(inputs)* a static function is never bound to a symbol the image records for another file
- *(library)* initialisers and short copies are matched whether the compiler made library calls of them or not
- *(frontend)* a strong definition of a function takes the place of a weak one, as the linker's choice does
- *(frontend)* a static initializer may read a const object or a string literal, as GCC folds them
- *(frontend)* an enumeration with a value that doesn't fit 32 bits is a 64-bit type, as in GCC

### Performance

- *(sat)* the tracing switches of the prover are read from the environment once, not at every query
- *(sat)* two bytes read from memory are tied by clauses that equal addresses force, about a third of the circuit they had
- *(sat)* a scratch prover reuses the memory of the previous one instead of growing new buffers for every query

### Testing

- ARMv8-M-only encodings are not compared with the ARMv7-M reference, and the edited DMA path is skipped where GCC does not make one

## [0.1.5](https://github.com/KarpelesLab/cverif/compare/v0.1.4...v0.1.5) - 2026-12-05

### Added

- *(loops)* an attempt that ran out of budget is resumed before cutting at path prefixes
- *(loops)* a variable-length array or alloca block live at a loop head is carried in the relation
- *(loops)* a pointer the source dereferenced and keeps through a loop is guessed not null at its head
- *(loops)* a step on which the binary jumps back and then leaves the function where the source stopped at a loop head adds a copy of the loop head there
- *(loops)* a loop added while an attempt runs is also tried cut at its body, where the binary enters a rotated loop by a jump over its test
- *(verify)* under --timeout every function is tried: one started with n functions still to start on j threads gets at most j/n of the time left
- *(atomics)* GCC's __atomic_* and __sync_* built-ins, clang's __c11_atomic_* and <stdatomic.h> are their operations with the barriers their memory order asks for; ldrex/strex/clrex are executed, and calls of the atomic library on ARMv6-M are the operation their name says
- *(library)* a pure library function called again with the same arguments over unchanged memory is the first call's value, and memcpy, memmove and memset into a local leave world memory as it was
- *(inputs)* code built with -ftrivial-auto-var-init=zero or =pattern (read from GCC's records, a compilation database or cverif's option) has a variable-length array's fill in its declaration, and with clang every local declared without an initialiser holds the fill

### Documentation

- *(how-it-works)* callees the binary never calls are followed from the start, and pointers dereferenced before a loop are not null at its head
- *(how-it-works)* rotated loops entered by a jump into the body or left at the bottom, also inside an inline callee
- *(how-it-works)* the normal forms that keep double words in 32-bit words, rotations and xor chains canonical, and deep fields lazy, and what of SHA-2 they prove

### Fixed

- *(loops)* a resumed attempt that runs out of budget leaves the stage that cuts at path prefixes its whole allowance
- *(loops)* a function whose only loops are in callees compared as calls is reported no-source-loop, not callee-loop
- *(c)* a local of a loop body whose address is taken stays reachable by callees from one round to the next, so a loop re-arming nlr_push on its body's buffer is proved again
- *(term)* the low word of a deep sum widened for its carry is the sum at its own width again, so clang's SHA-256 rounds for Cortex-M0+ are proved at -O1 to -O3
- *(library)* a memcpy, memmove or memset into part of a local leaves the bytes outside its range, and the other locals the callee can reach, as they were
- *(term)* a term printed for a diagnostic stops at a megabyte instead of exhausting memory on a term shared many times over
- *(c)* cverif's own <assert.h> makes assert a no-op where NDEBUG is defined, so builds with -DNDEBUG (trezor-crypto's) are not false differences
- *(term)* a rotation written with shifts is recognised when the right shift's normal form does not show the value shifted, as after some rounds of SHA-2
- *(verify)* under the stack-protector assumption no store through a pointer the function is given is read as a store to __stack_chk_guard, whether the guard is the library's or a global of the program, and a program's own __stack_chk_fail is compared as a call, not followed

### Performance

- *(discover)* the second matching run does not repeat the trials that failed in the first
- *(bv)* a renewed solver keeps the answers already given
- *(calls)* a callee the binary's code never calls is followed from the first attempt
- *(bv)* the circuit of a byte read compares it with the earlier reads in place, and a query's cache key is not copied to be looked up
- *(merge)* an instruction of an IT block that does not branch counts as a fork merging joins, so comparisons computed as values get the merged exploration
- *(term)* a field of a very deep bitwise term, or the low bits of a very deep sum, is kept as a field instead of copying the whole DAG at that width
- *(term)* 64-bit sums are kept in 32-bit words, so double-word arithmetic done in halves (adds/adc chains, rotations, bitwise operations word by word) meets the source's 64-bit computation without the solver
- *(term)* an extract pushed into a term is remembered, so a term shared many times over (the state of SHA-2 after some rounds) is walked once per field instead of once per path to it

### Testing

- *(qemu_diff)* a misaligned store-exclusive whose status goes to sp, lr or pc is not run on QEMU
- *(loops5)* gcc 14's find_global at -O2 for Cortex-M0+ may be bounded
- *(qemu_diff)* a misaligned store-exclusive QEMU fails without the alignment fault is a known difference
- *(hww)* the edited atomics are skipped without arm-none-eabi-gcc
- the test times are those of a recent CI run, so that the shares are balanced again
- *(dispatch,nlr,joins)* a mutant build is verified for the functions the test looks at only
- *(perf)* tidy the comment of the work-limit corpus
- *(perf)* the work-limit test runs gcd_of under a limit below what its proof now needs, since the callee's loop is proved
- *(hww)* trezor-crypto's sha256_Transform (gcc -O3 and -O2, Cortex-M3, -fstack-protector-all) and SHA-512's double-word arithmetic are proved at the test work limit; a wrong rotation, a wrong schedule word late in the rounds and a wrong 64-bit sum are mismatches

## [0.1.4](https://github.com/KarpelesLab/cverif/compare/v0.1.3...v0.1.4) - 2026-12-04

### Added

- *(loops)* a relation may say that a register holds a member read through a pointer local (`lex->chr0` of an inline helper) or a constant the explored path pins a value to, so clang's push_result_rule is proved
- *(loops)* a call in the right operand of `&&` or `||`, or compared with a null pointer, can be resumed by a step from a loop inside it, its left operand taken as it was, so clang's strspn and strcspn with strchr inline are proved
- *(loops)* a cut point added while an attempt runs at the head of an inner loop whose binary tests at the bottom of the body is tried again at the first block of the body when the attempt fails, so mp_map_rehash is proved on all three MicroPython builds
- *(calls)* a caller may rely on the caller-saved registers a callee's code leaves alone on every path (gcc's -fipa-ra), not only an assembly routine's single path
- *(loops)* an induction whose step from a loop head has too many paths is tried again, last, with cut points at the joins inside the loop body as well
- *(loops)* a state variable toggled or reflected about a constant (`q = 3 - q`) gets a range guess, so a quote-state scanner such as mp_repl_continue_with_input is proved
- *(calls)* a callee whose source never returns zero gives a nonzero result where its call is compared as a call, as the caller's compiler may have assumed

### Fixed

- *(loops)* a difference at a loop head on a path where the order of evaluation left open could be told apart (`f()->x = a[i]`) explores the path's subtree again in the other order, as a difference inside the segment does; cache format 48
- *(cache)* a cached result is reused only under the same CVERIF_NO_FOCUS, CVERIF_NO_RANGES, CVERIF_NO_CANDIDATES and CVERIF_CHECK_SAT, which change how the solver searches
- *(verify)* the checks that escaped locals lie apart, the range preconditions of statics and the label named by an asm-identity mismatch follow a fixed order, not a hasher's seed
- *(verify)* the short trials (candidate addresses, clones, library functions of the program) and the induction attempt are bounded in work units, not in wall-clock time
- *(joins)* a segment from a cut point on which the two sides arrive at different points counts only once the relations are settled, and the address implicated in more misses is the one dropped
- *(c)* a local whose block has ended is no longer reachable by later callees, its storage may hold a later local, and a new round of its block starts without its contents; cache format 42
- *(c)* an array is initialised from a wide string literal (u"…", U"…", L"…"), and universal character names in literals are code points
- *(memory)* a byte the source hands over that is the contents of a local it never wrote (an unset member of a copied struct, padding, a local passed before it is written) is not compared, so such copies prove instead of being reported as an escaping address; cache format 39

### Performance

- *(loops)* the blind search for a path round the loops goes on from where it stopped instead of running its paths again
- *(sym)* two accesses the path condition has twice been found to let overlap are not asked about again
- *(sym)* a store through a pointer read from the bytes a fixed-address read reads splits the path once on where it landed, and a read meets a store of unknown place once per access, not once per byte
- *(sym)* the rewrites of goals before the solver and the walks over terms use the crate's fast hash
- *(ranges)* the union of two sets and the inclusion of one in another are found by merging their intervals
- *(verify)* the largest functions are started first, so that a long one does not finish alone
- *(sat)* the heap of variables holds their activities, so that restoring its order stays within the heap
- *(bv)* term walks and the translation of terms reuse their buffers instead of allocating per term
- *(sat)* a focused solve empties its heap of variables at once, not one pop at a time
- *(verify)* the library contracts are checked while the functions are verified, not before

### Testing

- *(upy)* the MicroPython floor is 600 functions proved (603 measured)
- *(determinism)* the same corpus gives the same per-function status, paths and work twice in one process, on one thread and on four, and in two processes
- *(upy)* the MicroPython floor is 587 functions proved
- *(upy)* the MicroPython floor is 585 functions proved
- *(upy)* the MicroPython floor is 583 proved functions

## [0.1.3](https://github.com/KarpelesLab/cverif/compare/v0.1.2...v0.1.3) - 2026-12-04

### Documentation

- the README is a short introduction and the reference moves to docs/ pages

### Fixed

- *(detect)* constants in a linked image's ELF headers or zero fill are no longer addresses of read-only memory
- *(detect)* a single-register `pop {pc}` (`ldr.w pc, [sp], #4`) is a return, not a jump through a table
- *(test)* detect's build matrix and flag toggles run again on the corpus their weights were tuned on
- *(test)* the library test's wrong division routine links again, so it is checked instead of skipped without a word
- *(inputs)* `__FILE__` is the name the build gave the compiler: a compilation database's file, else the compile unit's DW_AT_name, headers of its tree named from its root, and -ffile-prefix-map / -fmacro-prefix-map applied as GCC does
- *(asm)* `.` in assembly sources is the location counter, so `b .`, `bne . + 4`, `ldr rX, =.` and `.word . - start` are what GNU as makes of them, not references to a symbol named `.`
- *(c)* GNU attributes are read wherever GCC takes them, and an asm label names the symbol of a function or object; cache format 38

### Performance

- *(sym)* a goal that what the conditions say outright makes true is proved without the solver: settled bits and choices, values equated with constants, and a symbol or load equated with another term are put in, into load addresses too
- *(sat)* a query is solved on the circuits of its own terms: propagation stays out of the circuits blasted for earlier queries, and a model is a counterexample once evaluation confirms it

### Testing

- a compile that fails with a toolchain that builds for the configuration panics with its diagnostics instead of skipping the test

## [0.1.2](https://github.com/KarpelesLab/cverif/compare/v0.1.1...v0.1.2) - 2026-12-04

### Added

- *(verify)* code built with a stack protector is proved under a named assumption that nothing changes __stack_chk_guard while the function runs, so its canary check is no call to __stack_chk_fail the source lacks
- *(loops)* induction steers its search for a path round the loops by the source's control-flow graph, so a loop behind many checks or in a followed callee is reached in a handful of paths
- *(thumb)* a double-word comparison made with SUBS and SBCS is the 64-bit comparison, and a double-word negation the 64-bit negation, so clang's MicroPython mp_mul_ll_overflow is proved
- *(loops)* a void function's tail calls to itself are proved as the loop the compiler makes of them, around its own loops, so MicroPython's c_if_cond is proved (gcc -Os and -O2)
- *(memory)* a local whose address leaves the function in any form (a byte of it in a buffer, a tagged pointer, an argument computed from it) is visible to every later callee, and the binary's place for it is found from the value it stores, so stash-and-dispatch code proves
- *(term)* a value put together a byte at a time from the bytes of another (b0 | b1 << 8 | b2 << 16 | b3 << 24) is that value, so a pointer read back from the bytes it was serialised into is the pointer
- *(asm)* GNU assembler macros (.macro with :req, :vararg and default parameters, \arg and \@ substitution, .exitm, .purgem, nested invocation) are expanded in assembly sources
- *(inputs)* each source file is read with the options of its own unit: the standard its compile unit records, `--compile-commands` for per-file flags, and `__STDC_HOSTED__` 1 unless the build was freestanding
- *(discover)* a jump through a register whose values, formed from the pc, all lie inside the function is followed as a jump inside it, so compiler-rt's ARMv6-M __aeabi_uidiv is found whole (418 bytes, its unrolled table code included) in a stripped image

### Fixed

- *(api)* Ctx and Prover are Send and Sync again, and sym::Write is no longer Copy
- *(verify)* a counterexample whose value only happens to fall where cverif puts what the binary lacks is asked for again outside that range, so a real difference is a mismatch, not an unsupported use of a missing address; cache format 36
- *(verify)* an access to a volatile object at an address the path proves equal to the source's is the source's access, so registers addressed through a pointer read from memory (libopencm3's REBASE) are no omitted volatile read
- *(callers)* a quotient or remainder of constants is a constant argument, so a static function every caller of which passes the length of an array is fitted to those lengths
- *(verify)* a call to a function that only jumps on is the call of the symbol at the address called, so memcpy and memset wrappers of an image linked with Rust and newlib's explicit_bzero are the functions the source calls
- *(test)* loops4's corpus includes stddef.h for e_pad's size_t, so its configurations build again instead of skipping silently; e_pad is expected proved except on clang
- *(loops)* the stage that cuts at path prefixes asks a solver of its own after the attempts from whole paths, so their circuits do not make its questions dearer
- *(loops)* a branch on an integer constant is no edge of the loops induction cuts, so a macro's do { } while (0) is not a loop to look for a path round
- *(discover)* the search for a source function's code is bounded by effort, not by time, so the names found are the same on any machine
- *(c)* a call through a pointer that may be a function whose activation is running is a call event, not followed into it again, so MicroPython's mp_call_function_0/_1, mp_call_method_n_kw and mp_make_raise_obj are proved (gcc -O2)
- *(c)* vendor sources GCC accepts are read: an empty declaration in a structure, a stray `@` or lone quote in a skipped group, an enumeration with a fixed underlying type, and `__FILE_NAME__`, `__BASE_FILE__`, `__INCLUDE_LEVEL__`

### Performance

- *(bv)* range reasoning on linear terms answers questions about where a pointer can point before any circuit is built, and the memory model asks it first whether two accesses coincide or are apart
- *(c)* a string literal the image does not hold is laid out eight bytes per store, so its contents cost an eighth of the terms and write-log entries (about 5% less work on the functions MicroPython gcc -Os proves, most in those that raise errors with compressed messages)
- *(term)* `const_diff` reads a constant difference off the operands' linear forms instead of building `a - b`, so the memory model's offset tests no longer add terms (about 11% less work on the functions MicroPython gcc -Os proves)
- *(sym)* evaluations of terms under a model memoise with the fast hasher
- *(sym)* memory logs are copied as plain data
- *(sat)* a simplification that deletes no clause does not walk every watch list
- *(term)* sums are built without intermediate vectors, and the region of an address is read without building its terms
- *(sat)* propagation walks a watch list where it is and copies clauses literal by literal

### Testing

- *(loops)* loops behind many failing checks, two loops in a row and a loop in an inlined helper are proved by the steered search, and their mutants are not

## [0.1.1](https://github.com/KarpelesLab/cverif/compare/v0.1.0...v0.1.1) - 2026-12-04

### Added

- *(ct)* a function a constant-time function gives secrets to is checked as constant time for them where its code is in the image, so -O0 and -Os builds with helpers out of line need no marks on the helpers
- *(loops)* an interpreter's re-armed exception loop and dispatch loop are cut once each at the place both sides agree on, and an order of evaluation left open is chosen per evaluation
- *(ct)* a constant-time function may declassify a value with DECLASSIFY(e), after which the machine code may depend on that value and on nothing more of the secrets; the examples of "Breaking Bad" (ASIA CCS 2025) are a constant-time corpus with the paper's leaky machine code as mutants
- *(loops)* a loop the binary enters at its test by a forward jump is proved: the long path offers the ordinary pairings too, and a cut from a path prefix is also tried at the loop's head and its other blocks, and past the loops already cut
- *(loops)* a loop whose head holds the address of the next pointer, a bound clamped on the way in, an index kept scaled across a call and an offset signed counter compared unsigned are proved: cut points after a pointer-chasing load, and guesses of such equalities and of a non-negative counter
- *(term)* a constant divided by a value of either sign is the unsigned quotient of the magnitudes, negated where the signs differ, so overflow checks by division compiled without a signed divide are proved
- *(loops)* a loop that hands a callee the address of a parameter on one way into it is proved: the local is carried across the loop head as visible to external code from the arrival that holds its address, and bound there to the place of the frame the relation gives it
- *(loops)* a rotated loop that tests a tag before its head, and a signed bound halved by a shift, are proved: the relation also guesses the low bits a path tested and that a halved signed variable is not negative
- *(inputs)* symbol tables can tag constant-time functions and secret objects

### Documentation

- review of "Breaking Bad: How Compilers Break Constant-Time Implementations" against cverif's constant-time checker, with the verdicts of 116 Cortex-M builds of the paper's examples

### Fixed

- *(test)* the compile cache names ExitStatus only in its unix-only code, so Windows builds have no unused import

### Other

- The test times list the tests that were split, scaled from a local run, in place of the tests they replace
- The README says how to run the whole suite locally four tests at a time, longest first across all test binaries
- The mutants of paths.c are checked in one test per toolchain, so that they run in parallel
- The real-world modules built by clang for Cortex-M0+ are checked at all levels in two tests that run in parallel
- Stripped firmware is rediscovered in one test per toolchain and level, so that they run in parallel
- The loop mutants are checked in one test per toolchain, so that they run in parallel
- The random-program regressions are checked in one test per target, so that they run in parallel
- Protected loops are checked in one test per configuration, so that they run in parallel
- The mutants of vla.c are checked in one test per toolchain, so that they run in parallel
- The dispatch mutants are checked in one test per toolchain, so that they run in parallel
- Internal functions fitted to their callers are checked in one test per toolchain and level, so that they run in parallel
- The mutants of joins.c are checked in one test per toolchain and level, so that they run in parallel
- Test compiles go through a cache of objects shared by all test binaries and kept across runs, keyed on the compiler, its arguments, its sources and every header it read
- A literal watched by at most four clauses keeps its watchers inside its watch list, without an allocation of its own
- The program's library routines are compared with the reference routines side by side
- Unit propagation without proof logging borrows the solver's fields once, with the same steps
- Terms are hash-consed in a table that stores each node once, and the prover's tables use a fast deterministic hasher, with read-only memory refined in the same order on every run
- The preprocessor finds a punctuator by its first character and shares macro definitions instead of copying them at every use
- Cache format 25: lazy inner cut points and directed join pairing each changed verdicts
- The joins corpus has a formatter whose digit loops only directed paths reach and a word fill counted down where the binary compares an end pointer, with mutants of both, and the MicroPython floor is 572
- Join cut points are paired from paths driven to each join on purpose, with a bound on a count the binary keeps as the distance between two pointers, so memset, mp_quicksort and a dozen more MicroPython functions are proved
- A function's own loops are tried with its callees' call stacks known, so that a callee's loop gets a cut point as a step goes round it, and the stage that cuts at path prefixes leaves innermost nested loops to that: mp_decompress_rom_string is proved
- A loop that no explored path goes round gets a cut point when a path of the induction goes round it, so an interpreter whose opcodes decode their operands in loops of their own, and MicroPython's skip_whitespace, are proved

### Testing

- *(upy)* the MicroPython floor is 578 functions proved

## [0.0.8](https://github.com/KarpelesLab/cverif/compare/v0.0.7...v0.0.8) - 2026-12-04

### Added

- constant-time verification of marked functions
- --assume no-snan, signalling-NaN inputs outside the contract
- *(thumb)* execute for the core the binary runs on
- *(compare)* prove loops by induction machine code against machine code
- *(loops)* prove unrolled loops with a remainder, callees with loops and recursion
- *(term)* chunked double-word remainders; fuzz tests for the new rules
- *(term)* nested quotients, quotient comparisons, byte reads as offset tests
- *(term)* normal forms for wide products, carries, factored reciprocals, rotations and SHA-2 bit functions
- asm lint, fence builtins, README; system events in tests
- inline assembly in C sources
- *(thumb)* assembler for inline asm text
- certify UNSAT answers with an independent proof checker (--certify)
- *(compare)* floating-point registers in machine-code comparison
- decode and execute FPv4/FPv5 floating-point instructions, AAPCS-VFP
- *(c)* volatile bit-fields and variadic definitions per the AAPCS
- *(term)* use the 8-byte alignment of the entry stack pointer when normalising

### Fixed

- an address in the initialiser of an object nothing reads does not escape
- a static only ever shifted right keeps the sign of its other values
- a static written only by name holds what its stores and initial value allow
- bit-field accesses take part in the type-based aliasing rules
- escape analysis through local pointers, structure access paths, one-byte flags
- decode UXTB16, SXTB16, UXTAB16, SXTAB16, PKHBT and PKHTB (Cortex-M4 DSP)
- bound an unsigned remainder in the normal form x - d*(x/d)
- a garbage result of a static function no caller reads is not unsupported
- give folded constants storage of their own, and unlocate what cannot be placed
- do not bind an object to a symbol smaller than itself
- an access through a pointer respects the declared type of named objects
- int and long are distinct types for the aliasing rules
- use the alignment of the entry stack pointer in compare mode too
- model static objects and functions the compiler removed, and pointer provenance
- locate objects defined in another translation unit
- a static function called only directly is verified through its callers
- decode SMMUL, SMMLA and SMMLS (Cortex-M4 DSP)
- *(fp)* compare floating-point values modulo NaN where they are observed
- *(compare)* carry the FP registers in the loop relation
- *(loops)* bound how far the source runs past its loop head
- *(thumb)* unaligned SP writes, writeback memory hints, misaligned LDM/LDRD

### Other

- Every public type that may grow is #[non_exhaustive], not only those that already did
- Public structs and enums that grow are #[non_exhaustive], so adding a field or a variant is no longer a breaking change
- A synchronised base case goes by a counter of the source before an accumulator, so GCC 13's -funroll-loops code for l_countdown and l_sum_bytes, which enters its remainder through a backward jump, is proved
- Cache format 22: the bound on a scaled remainder changes verdicts
- A multiple of an unsigned remainder, s*x - s*d*(x/d), is bounded by s*(d-1), so clang 20's OR of a scaled remainder index into an aligned frame is an addition
- The joins test asks for the loop proved only where the build that proves it can be made, not on runners with clang only
- The constant-time expectations know that GCC before 16 builds the comparison masks of cand_mask_lt and cand_select_nz without a branch on ARMv6-M
- The corpus <stdint.h> builds its types from GCC's predefined macros where the toolchain has no <stdint-gcc.h>, as Ubuntu's gcc-arm-none-eabi has not
- A pairing of one source iteration per machine iteration lets the source run on to its next loop head only in a last retry, after every other pairing, so that a wrong one does not take the budget of the others
- Cache format 21: the loop prover's restored pairings, the exclusive-or rule and the aliasing and specialised-caller changes change verdicts
- The stripped MicroPython test names the core of its raw image, as the build attributes of the ELF say
- sin_q15 and split_time_of_day are budget gaps again in the real-world test, as they are with clang 22 before and after the merge
- The mid-size discovery test names the core of its raw image, as the other raw-image tests do
- An internal function whose caller is itself specialised to its own callers is followed from their callers, not reported as a difference
- A member access through a pointer of unknown origin keeps it from lying partly in a named structure only under the compilers' aliasing reading, and int and long count as distinct types in the aliasing tiers test
- The constant-time test expects clang 22's branch-free absolute value to be proved constant time
- Two exclusive-or sums of the same terms, grouped differently, are equal by the term rules instead of by a solver that may give up on parity
- Unrolled loops with a remainder, synchronised base cases and constant-time obligations across loop heads are proved by induction again, as before the merge dropped them from the loop prover
- Discovery's trials of a function at another function's address cut only the function's own loops, so a start-up routine followed into main is not proved as main
- The MicroPython floor is 567 proved functions, and the loop module passes its call stacks without needless borrows
- In the step, arriving at a pair of loop heads that is no cut point is a failure of that path like any other, reported only once no guess is left to refute
- Loops of callees inside a function's own loops are cut too, and a callee cut a path prefix paired wrongly does not spoil the others
- Loops inside followed callees are cut there, and a loop head the binary copied has a cut point per copy
- The MicroPython floor is 565 proved
- A proof cut at joins is not claimed where a segment went through a call that may return twice
- A sample cut short where the binary wanders off records no readers of a second return
- The QEMU comparison builds its assignment with the seed field
- The MicroPython floor is 563 proved
- A join cut address is never one where the binary still tests flags set before it
- Loops are cut at their heads among the joins, and a sample stops where the source stopped
- Clippy-clean pairing of join cut points
- Join cut points are paired from path prefixes, with the binary's copy chosen by the way the source came
- A function whose paths run out of budget is proved segment by segment, cut where its paths join
- Cache format 18: the returns-twice loop proofs and the local statics changes each changed verdicts
- A volatile local kept across the second return in a frame slot that holds it at every call is proved
- The MicroPython floor counts one more proved function
- The facts that keep the stack out of read-only memory join the path condition only where a read may reach a local
- Only the callees a function's verification follows can make its calls return twice; the probe runs only for a function that makes such a call itself
- The stack is assumed not to lie in read-only memory of the image, so a table of constants read at a computed index is not a local
- The alignment of a local kept at a constant offset in the frame is settled without the solver
- Loops that call a function that may return twice are proved by induction, with volatile locals modelled at the second return
- The test times include the tests master gained
- Cache format 17
- A negated or complemented constant argument counts among the values a static function's callers pass
- A local static reached with a register offset is told apart from its namesakes too
- CI runs the test suite in six shares side by side, balanced by measured times, and the full sweeps and MicroPython nightly
- A local static that shares its name and size with others is the object its function's code is seen to use, when no other one is that object
- Linker stub and register-keeping analyses stop at the first undetermined branch instead of following a small function's loop without a budget
- the FPU clobber at a call walks the registers it sets
- Cache format 16
- Whether a block is at a fixed address is asked only for a long one
- A function of the source that only jumps to another one is not a linker stub
- Start-up code: a loop over a linked section and a memset/memcpy call are the same stores
- Library routines without source get verdicts of their own; linker stubs are calls to their targets
- the reference simulator executes SMMLS, the byte-pair extensions and PKH
- README describes the refined memory-model assumptions
- initialise local unions through a 4-byte member; register the third campaign's reductions
- regression for an OR with a constant in a frame address
- register the reductions of the second campaign; volatile objects of at most 32 bits
- random programs use string-initialised arrays; register int_long_alias.c
- random-program differential testing
- constant-time code: annotations, what is proved, timing model, compiler leaks
- *(ct)* constant-time corpus with GCC and clang for Cortex-M0/M3/M4/M7
- *(qemu)* give the executor each board's core; compare FP on M4/M33
- a freestanding <stdint.h> for toolchains without a C library
- *(qemu)* system instructions are events, FP instructions without an enabled FPU are known differences
- differential testing of the Thumb executor against QEMU
- certified corpus subset and fuzzing of the proof checker
- take master's form of the needless_range_loop fixes
- decoder module covers the floating-point extension
- clippy in the QEMU test
- floating-point semantics against QEMU's Cortex-M7
- hard-float support in the README; dump shows s0 results
- floating-point loops proved by induction, loop mutant
- hard-float corpora, mutants and VFP decoder round-trips
- satisfy clippy needless_range_loop

## [0.0.7](https://github.com/KarpelesLab/cverif/compare/v0.0.6...v0.0.7) - 2026-12-03

### Other

- MicroPython rows and floor after the loop relation changes
- Cuts from path prefixes have a work allowance of their own; the search for a whole path keeps its budget
- Dispatch loops: tests, mutants and the argument written down; cache format 12
- Loop facts: a variable only ever given constants stays within them
- Loop relations hold all their candidates at once; large switches decided by halving; cuts from path prefixes
- Members of one structure type: only a load against a store with a character type
- An unknown built-in is not an undeclared function
- A pointer pinned to one function keeps its inlined-target reading; the bounded sweep always holds what once failed
- An order that cannot be decided is not a difference; README on library values and evaluation orders; cache format 14
- A wider sweep as a test; static locals of one name, Boolean results of pointer calls, returned structures aligned below a word
- Calls of undeclared functions; regression tests for the false alarms, each with wrong binaries
- A direct call in the binary where the source calls through a pointer: follow the callee if it is not the pointer's target
- Members of one structure type are apart or the same; more built-ins; strchr in a constant string
- Orders of evaluation the language leaves open are tried before a difference is reported
- Library calls a hosted compiler computes itself: isdigit, isascii, toascii, ffs, one-byte memcmp, strchr as memchr
- A load written [pc, #n] is the literal load the binary has
- merging after path by path; MicroPython rows on this tip
- Merging is tried after the exploration path by path, and only where it can pay
- A library copy whose length a merged region chose is settled by a branch
- Whole-value path facts only where they settle the goal or fold a read

## [0.0.6](https://github.com/KarpelesLab/cverif/compare/v0.0.5...v0.0.6) - 2026-12-03

### Other

- first MicroPython row on the final tip
- MicroPython rows with merging, against the current master
- Cache format 7: the merge switch is part of the key
- MicroPython rows with merging, measured on the rebased tree
- A dump explores path by path
- State merging: README, scoreboard, floor of the MicroPython test
- State merging: settle merged addresses, resolve decided choices, fall back to paths
- State merging: small conditional regions without calls become if-then-else terms
- Profile where the paths of a function come from (CVERIF_DEBUG)
- Whole values the path fixes are put into the goal
- Internal functions given narrow unsigned values; a guess at a callee to follow does not replace the result
- Counts added to pointers stay inside an object; volatile locals across a second return
- Calls and objects are read through the declaration of the unit that uses them
- Internal errors name the caller that built an ill-formed term, and the way there
- Copies of assembly routines; a copy per translation unit test
- Names at several addresses: aliases of a copy, undecided copies, compiler clones; README
- A name at several addresses: each call is compared at the copy it reaches
- function count of the first row
- README scoreboard and MicroPython floor measured on the rebased tree
- clang row measured again
- The object-size assumption does not apply to volatile counters
- MicroPython floor and scoreboard after the loop work
- Ask the prover about a constant source value only when the next arrival agrees
- Counted loops tested with an end pointer: the object-size assumption
- BOUNDED tells a loop in a callee from no loop at all
- A path loops when it passes the loop head three times
- Loop relations over two moving source variables
- Loop relations: bases read from the source state, equalities the terms do not show
- Induction across a loop with locals visible to external code
- BOUNDED says why induction found no proof
- tests, README: floors for the patch review, discovery numbers and limits
- an internal error has no counterexample to replay
- compare routes, replayed counterexamples, measured numbers
- inferred linker symbols, what conditional names rest on, coverage recount
- a counterexample that does not reproduce makes the verdict INCONCLUSIVE
- run the counterexample of a DIFFERENT verdict on both functions
- decide each pair by the cheapest means that decides it
- a function that follows a referenced table is not data
- what is not proved on MicroPython, after this branch
- Cache format 6
- Path facts about single bits only, and only where they settle a goal; clones no interface fits stay unlisted
- The alignment of a local is stated for arrays and structures only
- A call through a pointer to a function the binary has no symbol for is that function
- Formatting; a name for the map of assembly blocks
- assembly sources and blocks, second returns into inlined callers, clones
- Functions GCC keeps only as a clone are verified against the clone
- Path facts in goals, complements in sums, aligned locals, pinned assembly callees
- Unreachable bytes after an assembly routine that never falls through are not a difference
- Inline assembly inside C functions, compared as blocks of instructions
- Routines written in assembly are compared with their source instruction by instruction
- Values computed from the address of a local; pointers into locals stay inside them
- Structures that LLVM splits into one object per member are located member by member
- Second returns into inlined functions; a structure passed across translation units
- divisions of one width; timing mark for the library contracts
- Internal errors are per-function results in compare and discovery too; ledger in the scoreboard
- Count each definition once, only what has code; compare fortify flags, hang stores, library definitions
- Changelog without merge entries

## [0.0.5](https://github.com/KarpelesLab/cverif/compare/v0.0.4...v0.0.5) - 2026-12-03

### Other

- test module last
- The verifier's panic hook leaves other panics alone
- MicroPython scoreboard after the alias-query work
- the provenance column of a recovered table is read back; README numbers
- names that share code are one callee; discover: ambiguous matches, retraction prefers the unproved name; tests and README
- When the solver gives up with the no-UB assumptions, what the path alone proves stands
- mid-size stripped image test; tests verify as the command line does
- tests reduced from the patch review (moved code and data, load/store order, a source per image, a patch that moves the layout); flagless pointer comparisons
- differences that need overlapping accesses, tables of pointers, callees followed one at a time, a source per image; discover: weak matches, names taken back by verification
- Folded functions and shared run-time routines; fuzz generator fix
- the generator of overlapping bit fields does not ask for an extract of no bits
- A panic while verifying one function is an INCONCLUSIVE 'internal error' for it
- identical functions folded by the compiler or the linker
- Ask with the no-UB assumptions from the start; equality of a sum with a constant stays bitwise
- Aliased function symbols: calls are compared by the code they reach, not by name
- A static function with a global alias is not fitted to the calls in its unit
- sums share one base, comparisons with a constant are intervals of it
- Name the assumption when a call to the program's own memcpy is read as the library's
- ignored reproducer for a plain store before an endless loop
- character members of two structure types are the compilers' reading; README
- calls whose return address is padding before data do not return; code that decides on call garbage is dead; a witness for differing calls
- the cache directory is trusted; stores before an endless loop
- Memory below the stack pointer does not survive an instruction that takes an exception
- pointers of the new image in comparisons, composite values and stored words; functions that cannot return
- fitted functions, aliasing tiers, callee facts, endless loops, cache
- Returned-parameter fact not for replaceable callees; cache key covers may_alias, coverage points and borrowed parameters; note on recovered symbol tables
- Callers' constants converted as the call converts them; fitted functions rest on their callers; struct-type aliasing only in the compilers' model
- Internal functions fitted to their callers: an unused unreadable helper does not disable it

## [0.0.4](https://github.com/KarpelesLab/cverif/compare/v0.0.3...v0.0.4) - 2026-12-02

### Other

- MicroPython scoreboard with the loop work on the merged tree
- MicroPython numbers and floors on the merged tree
- clang scoreboard after the strict-aliasing default
- CHANGELOG is generated by release-plz: drop the manual entries
- Loop work: lint, MicroPython numbers and floors, README limits
- README, changelog: cache and discovery at scale
- read-only objects equal up to pointers as a greatest fixpoint; same-instructions check; width-specific names for escaped slots
- Callees not in the image are compared as calls; an attempt that is not retried has no culprit
- Return values: keep the two-input probe, on a small budget; discovery comparison leaves out the start-up code
- firmware loop shapes with 21 mutants over four toolchains
- Coverage by directory and by object at scale; notes on unproved names; lint
- Discovery at scale, proof cache, faster startup
- aligned accesses of one size are the same bytes or disjoint
- Report the aliasing rules the source was held to; README: strict aliasing, internal functions, library names
- Callees compared as calls: a returned parameter is known, struct padding is not compared, strcmp of literals
- Program-defined memcpy/memset as library calls, __aeabi_memclr, literal labels, frozen pointers
- clang builds are verified under the typed-memory assumption
- hazards, endless loops, sizeof of variable type names, MicroPython numbers
- Objects whose address a callee receives must be aligned for their type
- Accesses below the stack pointer are hazards, not mismatches; --strict-stack
- Weak definitions in object files are never followed nor relied upon
- Endless loops are an end of the path on both sides
- Registers an assembly routine keeps: analyse the routine the call reaches
- scope of the structure and fortified-call assumptions; mutate: defines from the environment
- Loop proofs: deeper exploration when shallow paths are cut short, cut points at any block boundary, facts about source expressions
- Borrowed pointer parameters; callees the model cannot execute stay call events
- Internal functions fitted to their callers
- Second red-team pass: storage reused for another structure type, coverage of setjmp refusals, tests
- Strict aliasing as compilers implement it is the default; unsequenced side effects
- function pointers in data reached from code, adr+ldr pc tables, indirect tail calls; phase timings
- The binary's value is only asked of the solver once the source value is a literal address
- Fortified calls: the size argument must not stop a defined call; setjmp: stack released before a later call; vacuity audit
- sizeof of a type name with a variable array bound

## [0.0.3](https://github.com/KarpelesLab/cverif/compare/v0.0.2...v0.0.3) - 2026-12-02

### Other

- MicroPython numbers after the merge
- trying cverif on MicroPython
- Addresses within one local object compare by offset
- walk the new expression kinds (alloca, assembly events)
- Report what each modular result rests on; mutant tests for calls compared as calls and for cross-unit type compatibility
- Structural type compatibility across units, store-against-load aliasing, pointer arithmetic does not wrap, --typed-memory, --no-modular
- 16-bit branch relocations at the end of a section
- system instructions spelled as objdump does; unnamed special registers are not decoded
- Devirtualise only through compatible types; variadic areas die with their activation
- Follow callees the binary runs inline after guessing a pointer; a constant null pointer dereference is undefined; no-store ranges per segment
- tests against the ELF truth, damaged tables and hidden code; README
- Accesses below the stack pointer are refused; registers an assembly routine keeps; tests and README for VLAs and inline assembly
- MicroPython regression tests, script and scoreboard; library entry points, overflow built-ins, inline definition rules
- VLA and asm corpora with mutants; frame checks for a computed stack pointer
- Variable-length arrays and alloca: objects of dynamic size on both sides
- recover functions, data and names from images without a usable symbol table
- Fortified printf builtins, printf length contract, directives in macro arguments, attribute statements, cross-unit struct initialisers
- Compare calls to separately verified functions as events; witness for structural mismatches; fortified calls; declared-type aliasing for exposed locals
- Inline assembly: system instructions as events, functions written in assembly, calls that may return twice
- Front end: lenient per-file parsing, compiler predefines from the image, inline definitions, flexible array initialisers
- Raw images with symbols only: bytes nothing accounts for count as unproved
- Compare mode: stores above the entry stack pointer are compared (assumption caller-stack)

## [0.0.2](https://github.com/KarpelesLab/cverif/compare/v0.0.1...v0.0.2) - 2026-12-02

### Added

- verify soft-float C code against its machine code
- IEEE-754 floating point in the term language and the prover

### Other

- Unknown helper results are a function of the helper's arguments
- compare-mode pairs; object files written under unique names
- build objects atomically (parallel tests raced on the same file)
- keep the l_crc8 mutant as a regression object
- Loop-step paths measure the frame from the entry stack pointer
- explanations, nested stack escapes, return garbage, tests and README
- step budget, README section
- Binary-to-binary comparison: tests, pairing of statics, table pointers, three-way callers
- parameter names for narrow arguments
- Binary-to-binary comparison: cverif --compare old new [sources]
- no trailing padding after terms without a value
- Fuzzing of bounded products and their ranges
- Expose the symbolic representation: --explain, --dump, --dump-binary
- Product ranges, range-decided comparisons, magic division of bounded products, narrowed signed division; realworld gaps shrunk
- loops that go wrong late, in an unrolled copy or one step past the exit must not be proved by induction
- Machine hooks for binary-to-binary comparison: address remapping and peripheral access log
- parse with the ABI variant the binary records
- Shrink verification thread stacks from 512 MB to 32 MB; README: loops by induction
- Cap the prover's circuit size; mutation campaigns limited to 8 threads and tight budgets
- Fix overflow in the signed range of wide sums (found by the fuzzer); regression test
- binaries that are right only under over-broad aliasing / non-null / frozen-static assumptions; far-sp stores; realistic corpus in the campaign
- A store a megabyte or more below the entry stack pointer is not in the frame
- Loop induction under work budgets: half of the remaining work and time, forget solver give-ups afterwards
- Targeted fuzzing of the arithmetic normal forms; pointer differences divided whole
- Realistic corpus regression test; #if unsigned arithmetic, variadic macro arguments, offsetof subscripts
- lint, callee result shaping in the concrete comparison
- Firmware inputs: .bss has no load image; refuse HEX/S-record files that give an address two values
- Helper models: keep the defined result where the path excludes the undefined case; work limits in red-team tests
- Arithmetic corpus test matrix and arithmetic mutants
- Double-word division by divisors of 2^32-1, clz zero tests, linear forms for arithmetic done in halves
- Runtime helpers return an unknown value where their result is undefined
- Exact pointer differences; structures do not overlap unrelated objects; Clang local statics
- Front end: per-function unsupported, variadic definitions, statement expressions, typeof, _Generic, K&R, wide strings, aligned, preprocessor extensions
- relocation retargeting; pointer arguments, structure padding and undefined conversions in the concrete comparison
- Loop induction: peeled and unrolled loops, refined linear facts, branch-condition facts, tests
- describe the memory model and --mmio
- Red-team tests: adversarial binaries, coverage arithmetic, sampled mutation campaign
- Linked ELF: the section view must match what the program headers load
- Report stores outside the structure-result object as a mismatch
- Memory model: stack ownership, peripheral accesses, padded structure arguments
- Report stores into the caller's stack frame as a mismatch
- Refuse architecturally unpredictable encodings and interworking branches to even addresses
- Machine-code mutation campaign tool (examples/mutate)
- build-configuration report (compiler, target, flags, contradictions)
- Probe only arithmetic-heavy queries, with throttling; document limits
- fix multiplier operand roles by significant bits
- identify compiler, target and build flags with evidence (work in progress)
- Prove input-dependent loops by induction over a cut-point simulation relation
- C-side aliasing guarantees: TBAA, restrict, frozen statics, non-null dereference, distinct objects
- Const objects are not stored to; more realistic corpus modules (wip)
- state precisely what proofs and counterexamples rest on
- Parallel verification, deterministic work budgets, counterexample candidates
- String literals located through data pointers and compared by content; unlocated objects never give a mismatch
- Remainder tests, widening multiplies, narrow arguments, disjoint-or and extract/concat merges
- Whole-firmware inputs: per-unit symbol binding, linked ELF details, HEX/S-record/map
- Signed division normal forms: negative divisors, signed ranges, sign-extension of non-overflowing sums
- lint
- Differential test of the Thumb executor against an independent interpreter
- Memory model: exposed locals alias pointers obtained after the escape
- Follow the binary's enum-size ABI; range and nested designators; driver and state-machine corpus
- Bit-counting builtins, bswap fix, alignment and same-type non-overlap assumptions; first realistic corpus
- Arithmetic corpus; bit-count builtins, exact pointer differences, removed const tables

## [0.0.1](https://github.com/KarpelesLab/cverif/compare/v0.0.0...v0.0.1) - 2026-12-02

### Other

- Coverage output: --lcov (source), --drcov (binary), --json (full report)
- add badges
- Firmware profiles: clang and gcc, ROPI/RWPI, Cortex-M0+/M35P, all -O levels
- Bump actions/upload-artifact from 4 to 7 in the actions group
- update limits and test description
- formatting and lint
- Core fuzzing: memory shapes, seeds; fix mixed-width load addresses
- Fuzz the term normaliser and the prover against a reference semantics; fix two unsound rewrites
- External calls: escaping locals, runtime helpers, string literals, Cortex-M0/M4
- Structures by value, bit-fields, case ranges, compound literals, volatile objects
- Resolve computed jumps by enumerating their feasible targets
- Calls through function pointers
- use real tool output in the examples
- Model memory helpers, flatten sums, document the tool
- Shallow-first loop exploration, ROM refinement, polynomial normal form; more corpus
- Prove division-by-constant sequences; add flag detection tests
- Add symbolic executors and the equivalence driver; first end-to-end proofs
