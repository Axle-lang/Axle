# Codegen pipeline — 3 passes

`ProgramCodegen::compile(hir)` (`hir_codegen/ctx/program_codegen.rs`)
runs three passes on the immutable HIR. Errors **accumulate** across
passes — a single bad type declaration does not hide later
function-signature errors. The declaration passes (1 + 2) both run
before any bail; body emission (pass 3) is reached only when both
declaration passes are clean.

It is driven from `Compiler::compile_module` (`compiler/pipeline.rs`).
After lowering, `prepare_user_module` pins the target triple + data
layout, links in the extra bitcode blobs (`with_extra_bitcode` — the
CLI passes stdlib + runtime), prunes dead externals, and — when stdlib
bitcode was merged at `-O0` — runs a standalone `globaldce` so dead
stdlib bodies aren't codegen'd per compile (at `-O ≥ 1` the default
pass pipeline's own globaldce covers it). See
[`../optimization/overview.md`](../optimization/overview.md) for the
per-level pass pipeline.

Every emission path ends in `module.verify()` (`verify_module`, mapped
to a typed `module_verify_failed`). `prepare_user_module` verifies the
merged module before returning it, so every user-facing emit (binary /
ir / object / asm) fails there on invalid-but-linkable IR instead of as
an opaque pass-manager / lld error (or a silent `-O0` miscompile). The
bitcode-producing path (`compile_hir_to_bitcode`, used by the stdlib
build) runs the same verification on each module before publishing its
blob, so a malformed function — a return type disagreeing with its
`ret` operand, say — fails at its source module instead of as a
downstream `merge_bitcodes` `Invalid record`.

```
ProgramCodegen::compile(hir)
        │
        ▼
  Pass 1 — decl_types::declare_all           errors accumulate,
        │   (topo order on struct → struct)   no bail yet
        ▼
  Pass 2 — functions::declare                 errors accumulate,
        │   (signature + linkage + LLVM attrs)  no bail yet
        ▼
  ── both declaration passes clean? ──┬─ no ──▶ return accumulated errors
        │ yes                        │
        ▼                            (never reaches pass 3)
  TypeIndices::compute(hir) + mcg.freeze()     locks mcg.functions
        │
        ▼
  Pass 3 — functions::emit_body (per fn)
        │   1. fresh EmitState
        │   2. entry block
        │   3. bind params (alloca + store)
        │   4. stmt::dispatcher / expr::dispatcher
        │   5. emit_function_exit chain
        ▼
     LLVM Module ──▶ module.verify() ──▶ optimize / emit
```

A bad type declaration in pass 1 does not hide a bad function signature in
pass 2 — both run to completion before either error set is inspected; only a
clean pair of declaration passes reaches pass 3, since body emission indexes
`mcg.functions` by the frozen `FunctionId` table pass 2 built.

## Pass 1 — declare types

`decl_types::declare_all` registers every user struct/class in the LLVM context in **topological order**, so field references resolve when bodies emit.

```
struct A { b: B }    // A depends on B
struct B { x: i32 }  // B must be declared before A
```

Topo order is computed via DFS on the struct → struct dependency graph.

## Pass 2 — declare functions

`functions::declare` turns each `HirFunction` into an LLVM `FunctionValue` with:
- The right signature (params + return)
- The right linkage (`internal` for user fns, `external` for exports)
- LLVM attributes derived from sema analyses (purity, may_throw, termination → `memory()`, `nounwind`, `willreturn`, …)

Class tables (`constructors`, `class_bases`, `class_by_name`) are populated here for `new`, `super(...)`, and `self` lowering.

After this pass, `TypeIndices::compute(hir)` populates the derived
type/ctor/base-chain indices, then `mcg.freeze()` locks `mcg.functions`:
no new user fn can be declared. `assert!(!self.frozen)` guards every
subsequent `declare_function` call.

## Pass 3 — emit bodies

`functions::emit_body` for each fn (skipping `extern "C" fn` extern decls
and unsubstituted generic-class template methods):
1. Allocates a fresh `EmitState`
2. Creates the entry block
3. Binds parameters via `alloca` + `store`
4. Dispatches the body through the exhaustive `stmt::dispatcher` / `expr::dispatcher`
5. Runs the `emit_function_exit` chain (`exit.rs`) on every exit edge — in order: active `finally` bodies, then the cleanup chain (`synchronized` unlocks), then owned-FFI-string frees, then the per-function arena rewind, then alloca-lifetime close, then the default terminator (`ret void` / `ret value` / `unreachable`). A source `defer` is not a step: `hir_passes::drop_insertion` already placed its body in the HIR ahead of the exit, interleaved with the scope's releases

## The L0 IR kernel — `cg.ir()`

The raw LLVM plumbing every lowerer needs is not driven off the inkwell
`Builder` directly: it goes through `axle_codegen_kernel::ir::FnBuilder`, the
L0 (HIR-agnostic, `#![forbid(unsafe_code)]`) IR-assembly carrier acquired
via `ProgramCodegen::ir()` (`hir_codegen/ctx/llvm_helpers.rs`). The
kernel never reads the HIR — deciding *what* to emit stays in
`axle_codegen`; the kernel refuses the invalid-IR shapes that only
`module.verify()` would reject downstream, as typed
`IrError::Shape(&'static str)` errors in every build profile:

- **Terminators** (`br` / `cond_br` / `ret` / `switch` / `unreachable`)
  pass `require_open_block` — a second terminator on an already-sealed
  block is a `Shape` error, not verifier-stage corruption.
- **φ-nodes**: `phi(ty, incomings, label)` rejects an empty incoming set
  and any incoming whose type differs from `ty`. The two-phase
  loop-header case (incomings added after the back-edge exists) goes
  through the `PhiSeal` type-state — `phi_seal(ty, label)` →
  `add_incoming(…)` (chainable) → `seal()`, which enforces non-empty +
  type-consistent at the seal point. That two-phase shape is the *only*
  reason to reach for `phi_seal`: the loop-header φ in
  `loops/range/mod.rs` is codegen's single `phi_seal` site, because its
  back-edge incoming does not exist yet when the φ is created. A 2-way
  merge whose branch outcomes are both already in hand is a diamond and
  goes through `Diamond::seal` instead.
- **Diamonds**: `Diamond::seal(fb, ty, then, els, label)` joins a 2-way
  merge over all four live/dead-branch shapes (both live → 2-incoming φ,
  or the bare value when the arms are the identical SSA value; one live
  → 1-incoming φ; both dead → `unreachable` + a zero of `ty`). Every
  2-way join in codegen rides it — the if-expression / ternary /
  null-coalesce diamonds, `&&` / `||` short-circuit, the arena fast/slow
  merge, `Shared::try_unwrap`'s recovered/contended join, the await
  timeout merge, the spawn thunk's boxed/throw join, the nullable
  string-equality join. A hand-written merge φ is how the both-dead
  shape gets forgotten site by site.

  | `then` branch | `els` branch | Emitted merge |
  |---|---|---|
  | live | live, same SSA value as `then` | the shared value, no φ |
  | live | live, different value | 2-incoming `phi` |
  | live | dead (terminated) | 1-incoming `phi` (the live value) |
  | dead | live | 1-incoming `phi` (the live value) |
  | dead | dead | `unreachable` + a zero of `ty` |
- **General GEPs**: an address computation at a computed index or a
  byte offset goes through the kernel's `unsafe` GEP family —
  `element_gep(ElemGep::{Inline,Flat}, ptr, idx, label)` for an element,
  `byte_gep(ptr, offset, label)` for a byte-granular step (including the
  `shared_{strong,weak,size}_field` header accessors built on it).
  `ElemGep` binds the index count to the pointee type, so the
  `[0, i]`-on-a-scalar / `[i]`-on-an-array mismatch is unrepresentable.
  Codegen calls neither `gep_in_bounds` nor `gep` directly: dropping
  `inbounds` costs the address folding it enables, so a site that cannot
  prove its index stays in the allocation is a site whose bounds fact is
  missing, not one that spells its GEP differently.
- **Allocas**: `alloca_in_entry` is the kernel's only alloca op, and
  codegen reaches it through the one canonical wrapper
  `ProgramCodegen::build_entry_alloca` (`alloc/stack.rs`) — every stack
  slot lands in the entry block, where `mem2reg` can promote it.
- **Aggregates**: `insert_field` takes a struct and answers one, so a run
  of inserts building a fat pointer or a tagged nullable chains without a
  downcast between each.
- **Ops**: the arithmetic / bitwise / shift / cast wrappers are generic
  over the kernel's `IntOperand` / `FloatOperand`, so one wrapper serves
  scalar and SIMD operands (`int_signed_div` / `int_unsigned_div`,
  `int_nsw_add` for induction increments, …). Where one machine
  instruction is selected by signedness the door takes a `Signedness`
  rather than splitting in two: `right_shift`, `int_to_float`,
  `int_widen` and `int_resize` each name the operation and take the
  fact. The SIMD compares and element ops live in the kernel's
  `builder/vector.rs`, because a lane-wise compare answers a mask where
  a scalar one answers a `Cond` a branch may test.

Value downcasts are typed too: the free `expect_int` / `expect_float` /
`expect_ptr` / `expect_struct` / `expect_vector` family
(`axle_codegen_kernel::downcast`) replaces LLVM's panicking narrowing —
the caller states its operand-kind invariant and a mismatch surfaces as
the named `Shape` error. `ProgramCodegen::lower_int` / `lower_ptr` fold
the common "lower this expr, read it as int/ptr" pairing.

The back end names no LLVM type at all: `inkwell` is absent from
`axle_codegen`'s manifest, so a file reaching for one does not compile.
Everything it needs comes out of the kernel's `ir::Context` — the module
it opens, the builder it emits through, and the `types::Types` family its
type mapper reads.

`IrError` maps back to `CodegenError` through one `From` impl
(structural violations render via `error::msg::ir_shape_violation`).
Three gates pin the boundary: `axle_internal_lint`'s `raw-builder-in-codegen`
(no raw `cg.mcg.builder` use — the general GEP family the kernel's
`deny(unsafe_code)` hosts behind its single `builder/gep.rs` exemption is
reached through `cg.ir()` like every other op, each call site carrying the
`// SAFETY:` note that discharges its in-bounds obligation),
`tools/watchdogs/check_alloca_in_entry.sh` (no `.alloca(`
outside `alloc/stack.rs`), and `axle_internal_lint`'s `panicking-downcast`
(no panicking `into_*_value()` / `into_*_type()` in production).

## Exhaustiveness — invariant

Expr/stmt dispatchers have **no** wildcard arm on `HirExprKind` / `HirStmtKind` / `HirCallTarget`. Adding a HIR variant breaks codegen compilation until handled.

Variants sema rejects upstream (`AsyncBlock` → E0701, `Lambda` → E0700)
reach `expr/stubs.rs`, which returns an `internal_err` — unreachable in
a sema-clean compile, firing only on a bypassed check. Statement kinds
sema lowers away or rejects upstream (`TryResources` → E0703,
`NestedItem::Type` → E0705) return an `internal_err` at their dispatcher
arm. Genuinely-unsupported shapes that slip through (e.g.
`CastKind::Downcast` without RTTI, `HirCallTarget::Import`) return
`CodegenError::Unsupported { feature }` at their site; the
`check_unsupported_in_codegen.sh` watchdog caps those sites. Every path
is explicit, never silent.

## See also

- [`state-carriers.md`](state-carriers.md) — `ProgramCodegen` / `ModuleCg` / `EmitState`
- [`dispatch.md`](dispatch.md) — how dispatchers are organised
- [`../types/type-mapping.md`](../types/type-mapping.md) — Pass 1 detail
- `crates/3-codegen/axle_codegen_kernel/README.md` — the L0 kernel's own contract (R-09, `tools/watchdogs/check_l0_purity.sh`)
