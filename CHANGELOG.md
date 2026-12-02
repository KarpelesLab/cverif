# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.0.1](https://github.com/KarpelesLab/cverif/compare/v0.0.0...v0.0.1) - 2026-12-02

### Other

- Coverage output: --lcov (source), --drcov (binary), --json (full report)
- add badges
- Firmware profiles: clang and gcc, ROPI/RWPI, Cortex-M0+/M35P, all -O levels
- Bump actions/upload-artifact from 4 to 7 in the actions group
- update limits and test description
- Merge external-call work: escaping locals, runtime helpers, Cortex-M0/M4
- Merge master; structures returned through memory by external functions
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
