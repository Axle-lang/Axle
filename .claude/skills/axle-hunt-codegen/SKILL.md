---
name: axle-hunt-codegen
description: "Bug-hunt map of `axle_codegen` — the HIR→LLVM lowering (`axle_codegen_lowering`: the exhaustive expression and statement dispatchers, memory and GEP/index lowering, allocation, loops, exceptions and unwinding, concurrency, div guards, builtins, vector builtins, attributes and metadata), the `compiler/` driver (codegen units, stdlib/runtime bitcode folding) and `binary/` emission. Codegen transcribes sema's stamps: the failures are a fact re-derived, an over-claimed attribute or alignment, invalid-but-linkable IR, and a path that skips a release or a guard. Use when auditing or changing a lowerer, an attribute, or the emission path."
---

# Hunting in codegen

Part of `axle-guide-bug-hunt`. **Sema decides, codegen transcribes.** A codegen bug is usually
one of: it decided something itself (CONV-001), it transcribed a stamp wrongly, it told LLVM
something stronger than sema proved, or it emitted IR that is valid enough to link and wrong.

## The region

- `axle_codegen_lowering/src/`: `expr/` and `stmt/` (the two exhaustive dispatchers), `mem/` (`index/` GEP + length guard, `new_array`, `array_alloc_guards`), `alloc/` (tier emitters, `refcount/`), `aggregates/`, `loops/`, `ops/` (arith, `div_guard`), `exceptions/` (unwind, post-call check), `concurrency/`, `assignment/`, `builtins/`, `vector_builtins/`, `optimization/` (attrs, metadata, intrinsics), `ctx/` (`ProgramCodegen`, `EmitState`), `read/` (the only place the HIR is read), `types/`, `functions/`, `closures/`, `runtime/`, `exit/`.
- `compiler/` (`pipeline`, `emit`, `parallel`, `fold`) and `binary/` (object emit, linker, lib lookup, target spec); `labels/`; `error/`.

## Read first

- @docs/internal/codegen/README.md, @docs/internal/codegen/pipeline/ (dispatch contract), @docs/internal/codegen/lowering/ (calls, control-flow, loops, exceptions, concurrency, memory), @docs/internal/codegen/optimization/ (attrs-fn, attrs-param, metadata, runtime-attrs, lifetime-fn, const-div)
- @docs/internal/codegen/runtime-interface/, @docs/internal/codegen/binary/, @docs/internal/codegen/introspection.md
- `axle-hunt-kernels` (the guarded builder codegen assembles through) and `axle-guide-kernel`.

## Relations worth knowing (discovered, not assumed)

- **The HIR is read in one place**: `axle_codegen_lowering/src/read/`. Anything fact-deriving elsewhere is a lint finding (`hir-fact-call-in-codegen`, `kind-match-outside-dispatcher`).
- **A guard and its GEP read the same stamp.** Index lowering splits addressing (`gep.rs`) from the length guard (`length.rs`) over one stamped `HirLenSource`, so they cannot name different buffers. `IndexAccess` groups the three stamps that travel together. One unsigned `icmp uge` covers both bounds; with **no length** (a scalar `HeapOwned<T>` or raw `ptr<T>`) reading a header would compare against whatever precedes the allocation — such an access must not be guarded by header.
- **The array header `[i64 capacity | i64 length]` is a contract shared by four parties**: `axle_common::limits` (offsets and `const` asserts), index guards, the free/element-cleanup walk, and the runtime (`join.rs` reads the byte size back from the header, `CountBound::HeaderRoundTrip`). Changing it means all four.
- **Attributes are plans, then applications.** `param_attrs/{annotated,nullness,dereferenceable,…}` and `return_attrs::plan` project sema stamps (`abi_attrs`, `return_nullability`, `returns_fresh_alloc`) into comparable data; `axle_codegen_llvm_kernel::annotate::attributes::declare` applies them. `may_throw` disqualifies every claim about the returned *value* (but not `noalias` on a fresh allocation). `dereferenceable(n)` "overstating is UB on a speculated load" — `n` must be a *proven lower bound*.
- **Exceptions have two transports**: a thread-local slot polled after calls inside may-throw functions, and a failure carried in the return. On propagation the caller takes the exception into SSA **before** running active `finally`s (so a call inside a `finally` cannot re-observe it), clears the slot, runs cleanups, and re-arms with `__axle_throw` afterwards. Check every new unwind path against that order.
- **Codegen units**: `units::plan` partitions bodies; each unit lowers in its own LLVM context on its own thread; the link is serial. The stdlib and runtime bitcode are folded **by need** into the module (cross-module inlining) — a symbol reached only through a pointer must be listed as visible.
- **`module.verify()` is not run by the real build**: invalid-but-linkable IR ships silently. `axle_verify` and the fuzz harness are the only gates that see it.

## How a bug is born here

- A fact **re-derived** in codegen from HIR shape instead of read from a stamp → the two diverge as sema evolves.
- **Over-claimed IR**: `inbounds`, `nsw/nuw`, `!range`, `nonnull`, `noalias`, `align N`, `!tbaa`, `allocsize`. TBAA has no char node: a wide access into a byte buffer must be untagged (`AccessBytes::Reinterpreted`, `align 1`, no `!tbaa`/`!range`) and go through the unaligned load/store door. The allocation base alignment is the allocators' guarantee (`ALLOCATION_ALIGN`), not the element's.
- **Operand order and operand roles**: `calloc(1, total)` keeps the byte total last; a reader that takes "the last `i64` operand" depends on it.
- **Entry-block allocas** vs allocas in loops (stack growth); lifetime markers on the wrong scope.
- **A match with `_ =>` over HIR** hides a new variant at runtime; the dispatchers must be exhaustive.
- **A path that skips the release or the poll**: early exit, unwind, spawn thunk before reading a value a raising target left undefined.
- **Signed division**: the `sdiv` guard (`INT_MIN / -1`, divisor zero) — never elide it on a premise about increments (Axle integer arithmetic wraps).

## Census

- `Grep` `match &.*\.kind` outside the dispatchers; `Grep` `fn .*\(&Hir[A-Za-z]+\) -> (bool|Option|u64|u32|usize|String)`.
- `Grep` `build_(gep|in_bounds_gep)|inbounds` — each GEP's proof.
- `Grep` `add_attribute|set_.*metadata|tbaa|range|nonnull|noalias|dereferenceable|align` writers — each claim's source stamp.
- `Grep` `"[a-z_.]+"` string literals handed to the builder (labels belong in `labels/`); `Grep` `__axle_[a-z_]+"` inline symbol literals.
- `Grep` `unwrap\(\)|expect\(|panic!|unreachable!`.

## Tests and tools

Unit tests with hand-built HIR in `axle_codegen_lowering/src/**/tests.rs` **paired** with real front-end samples; IR-text guards in `axle_cli/tests/integration/*_ir.rs` (read raw with `emit_ir_raw` when the point is what codegen emitted, optimised when the point is what survived) and `codegen_emission_guards.rs`; the IR floor (`bench_ir_floor`); the sweeps (`codegen_unit_equivalence`, `opt_floor_equivalence`, `alloc_balanced`); `axle_verify` and the `intensive_fuzz` bin for verifier rejections; `axle_why ir:<ssa>` to get from a value back to the node that produced it.

## Reports

`.claude/audit/codegen/HIR_CODEGEN_<subfolder>_<subject>_<date>.md` (`mem`, `alloc`, `exceptions`, `ops`, `concurrency`, `optimization`, …), `…/CODEGEN_COMPILER_…`, `…/CODEGEN_BINARY_…`.
