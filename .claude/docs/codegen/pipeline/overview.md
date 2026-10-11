# Codegen pipeline — 3 passes

`ProgramCodegen::compile(hir)` (`hir_codegen/ctx/program_codegen.rs`)
runs three passes on the immutable HIR. Errors **accumulate** across
passes — a single bad type declaration does not hide later
function-signature errors. The declaration passes (1 + 2) both run
before any bail; body emission (pass 3) is reached only when both
declaration passes are clean.

It is driven from `Compiler::compile_module` (`compiler/pipeline.rs`).
After lowering, `prepare_user_module` pins the target triple + data
layout, folds in the extra bitcode blobs (`with_extra_bitcode` — the
CLI passes stdlib + runtime) by need
([`bitcode-fold.md`](bitcode-fold.md)), prunes dead externals, and —
when stdlib bitcode was merged — internalizes and runs a standalone
`globaldce` at every level, so no dead stdlib body reaches the pass
pipeline or object emit. It then stamps the stack probe on every definition
for a target whose task stacks grow on a fault, and an unwind table on every
definition of every target (`post_link::stamp_stack_probes` /
`post_link::stamp_unwind_tables` — the finished module is the one stamping
point, since the declaration plan carries neither and a synthesised thunk or a
folded blob body never met it; `compile_hir_to_bitcode` calls the same passes;
see [`../optimization/attrs-fn.md`](../optimization/attrs-fn.md)), and on Linux
gives each definition its own section. After the `default<O…>` pipeline runs,
`post_link::normalize_module_attrs` re-asserts two attribute invariants LLVM's
inference can contradict — the entry point is not `cold`, and a body with no EH
pad carries no personality (Axle's polling exception model emits no
`invoke` / `landingpad`). It never strips `noreturn`: the attribute is a fact
about the body, so a never-returning function keeps it. See
[`../optimization/attrs-fn.md`](../optimization/attrs-fn.md#invariants-re-asserted-on-the-finished-module).
See [`../optimization/overview.md`](../optimization/overview.md) for the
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

`functions::declare` turns each `HirFunction` into an LLVM `Function` with:
- The right signature (params + return)
- The right linkage (`internal` for user fns, `external` for exports)
- LLVM attributes derived from sema analyses (purity, may_throw, termination → `memory()`, `nounwind`, `mustprogress`, …)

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
5. Runs the `emit_function_exit` chain (`exit/clean.rs`) on every exit edge — in order: active `finally` bodies, then the cleanup chain (`synchronized` unlocks), then owned-FFI-string frees, then the per-function arena rewind, then alloca-lifetime close, then the default terminator (`ret void` / `ret value` / `unreachable`). A source `defer` is not a step: `hir_passes::drop_insertion` already placed its body in the HIR ahead of the exit, interleaved with the scope's releases

## The L0 IR kernel — `cg.ir()`

The raw LLVM plumbing every lowerer needs is not driven off the LLVM
builder directly: it goes through `axle_codegen_kernel::ir::FnBuilder`, the
L0 (HIR-agnostic, `#![deny(unsafe_code)]`) IR-assembly carrier acquired
via `ProgramCodegen::ir()` (`hir_codegen/ctx/llvm_helpers.rs`). The
kernel never reads the HIR — deciding *what* to emit stays in
`axle_codegen`; the kernel refuses the invalid-IR shapes that only
`module.verify()` would reject downstream, as typed
`IrError::Shape(&'static str)` errors in every build profile:

- **Anything written at the end of a block** passes `require_open_block`,
  because the hazard is writing *after* a terminator and not only writing
  a second one: an ordinary `add` appended past a `ret` is equally invalid
  IR that equally still links. The guard rides the three emission doors
  (`emit`, `emit_named`, `emit_at`), so a door reaches it by crossing to
  LLVM at all; `emit_named` is what lets the terminators — `br` /
  `cond_br` / `ret` / `switch` / `unreachable` — and the two `gep`s name
  themselves in the refusal instead of answering for a family. A carrier
  positioned *inside* a block (`with_position_before`, and the hoist at a
  block's top) is exempt: writing before an instruction is sound however
  the block ends, which is what makes the entry-block alloca hoist legal
  at all.
- **φ-nodes**: `phi(ty, incomings, label)` rejects an empty incoming set
  and any incoming whose type differs from `ty`. The two-phase
  loop-header case (incomings added after the back-edge exists) goes
  through the `PhiSeal` type-state — `phi_seal(ty, label)` →
  `add_incoming(…)` (chainable) → `seal()`, which enforces non-empty +
  type-consistent at the seal point. That two-phase shape is the *only*
  reason to reach for `phi_seal`: the loop-header φ in
  `loops/range/mod.rs` is codegen's single `phi_seal` site, because its
  back-edge incoming does not exist yet when the φ is created. A 2-way
  merge whose blocks codegen would otherwise append itself is a **region**.
- **Regions** (`axle_codegen_kernel::regions`): a shape a back end would
  otherwise assemble out of `append` and `cond_br` — open it, fill the arms,
  close it. Each is `#[must_use]`, so a region left open is a compile error
  rather than a block without a terminator.

  | Region | Shape | Who takes it |
  |---|---|---|
  | `CondBranch` → `CondBranchElse` | the two-armed diamond: `open(ir, cond, CondBranchLabels)`, fill the `then` arm, `otherwise(ir, value)`, fill the `else` arm, then `seal(ir, ty, value, label)` for a value or `close(ir)` for none | `expr/control.rs`, `stmt/if_stmt.rs`, `alloc/{arena_alloc,arena_inline,transitions}.rs`, `concurrency/{await_op,thunk}.rs`, `ops/magic_div.rs` |
  | `CondGuard` | the one-armed region — work on the true edge, nothing on the false one, and no empty `else` block to pay for | `alloc/refcount/`, `expr/{control,logic}.rs`, `stmt/if_stmt.rs`, `mem/prefetch.rs`, `ops/cmp/strings.rs`, `concurrency/join_resume.rs` |
  | `NullGuard` | a one-armed region whose condition is "this pointer is non-null" | `alloc/{free,array_free}.rs`, `alloc/refcount/`, `mem/{field,reclaim_slot}.rs` |
  | `CountedLoop` | header / body / latch / exit around an induction variable, over a caller-supplied entry slot | `aggregates/array/{concat,fill}.rs`, `alloc/array_free.rs`, `concurrency/join_narrow.rs` |
  | `TagSwitch` | the n-way branch on a tag | `expr/trait_dispatch.rs` (the vtable dispatch), `stmt/drop_enum.rs` (the per-variant teardown) |
  | `FastPath` | a hot arm with one named fallback every guard routes to | `builtins/string_clone.rs` — three preconditions, one shared slow call |
  | `SynthFn` | a function the compiler invents, with a region to open inside it | `concurrency/thunk.rs` (the spawn thunk), `concurrency/join_resume.rs` (the join state machine), `expr/fn_value.rs` (a closure's code pointer), `alloc/arena_ops.rs` (the arena-handoff operations); each opens under `emit_under_fresh_state` |

  Every one of them ends at the kernel's internal 2-way φ seal, which decides
  on **which arms reached the merge** and covers all four live/dead shapes
  (both live → 2-incoming φ, or the bare value when the arms are the identical
  SSA value; one live → 1-incoming φ; both dead → `unreachable` + a zero of
  `ty`). Every 2-way join in codegen rides one — the if-expression / ternary /
  null-coalesce diamonds, `&&` / `||` short-circuit, the arena fast/slow merge,
  `Shared::try_unwrap`'s recovered/contended join, the await timeout merge, the
  spawn thunk's boxed/throw join, the nullable string-equality join. A
  hand-written merge φ is how the both-dead shape gets forgotten site by site;
  `axle_internal_lint`'s `raw-cond-br-outside-region` is what keeps one from
  being written.

  | `then` branch | `els` branch | Emitted merge |
  |---|---|---|
  | live | live, same SSA value as `then` | the shared value, no φ |
  | live | live, different value | 2-incoming `phi` |
  | live | dead (terminated) | 1-incoming `phi` (the live value) |
  | dead | live | 1-incoming `phi` (the live value) |
  | dead | dead | `unreachable` + a zero of `ty` |
- **Element addresses**: `element_addr(shape, ptr, idx, proof, label)` answers
  an `Addr` — the address *and* the element type it was computed through, so a
  load or a store at it cannot ask for a width the addressing did not use.
  `ElemGep::{Inline,Flat}` binds the index count to the pointee type, making
  the `[0, i]`-on-a-scalar / `[i]`-on-an-array mismatch unrepresentable. The
  `proof` is the point: `IndexProof::Bounded(InBounds)` carries the evidence
  the `inbounds` claim rests on — a guard's own output, a constant discharged
  against a constant length, or a named `InBounds::assume_static` — while
  `IndexProof::Unbounded { because }` routes to `element_gep_unchecked`, the
  GEP that makes no claim and says why. A site with no bound is a site whose
  bounds fact is missing, not one that spells its GEP differently.
  `byte_gep(ptr, offset, label)` is the byte-granular step, and the header
  accessors (`header_slot`, and `mem::ObjectHeaders` above it) ride it.
- **Slots**: `slot_in_entry` is the kernel's only alloca op, and codegen
  reaches it through the one canonical wrapper `ProgramCodegen::entry_slot`
  (`alloc/stack.rs`) — every stack slot lands in the entry block, where
  `mem2reg` can promote it, and each answers an `Addr` carrying the type it
  was allocated at, so a later read cannot pick its own width. The wrapper
  also registers the `llvm.lifetime.start` beside the alloca and the slot for
  the matching `.end`. A caller that genuinely needs the bare pointer says
  `.ptr()`, which leaves the reach for one visible at the site that wanted it.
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

Value downcasts are typed too: the `downcast::expect_int` / `expect_float` /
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

### Three carriers, and why they are three

`ProgramCodegen` hands out three, each answering a question the other two
cannot, so a site reaches for the one whose preconditions it actually meets:

| Door | Carrier | Precondition |
|---|---|---|
| `cg.ir()` | `ir::FnBuilder` | a positioned builder — it *emits* |
| `cg.md()` | `annotate::MdBuilder` | none: a metadata stamp annotates an instruction that already exists, and several stampers run where no block is open at all |
| `cg.types()` | `types::Types` | none: a width, a struct shape, a signature being declared — the same family a lowerer names, so the two cannot answer differently |

`cg.md()` is not a thinner `cg.ir()`. Demanding a positioned builder for a
stamp is what sends a caller looking for a context it does not have, and the
`!tbaa` / `!range` / `!noundef` / `!align` stampers, `branch_weights::attach`
and the TBAA tree are all in that position.

`IrError` maps back to `CodegenError` through one `From` impl
(structural violations render via `error::msg::ir_shape_violation`).
Three gates pin the boundary: `axle_internal_lint`'s `raw-builder-in-codegen`
(no raw `cg.mcg.builder` use — the general GEP family the kernel's
`deny(unsafe_code)` hosts behind its `builder/gep.rs` exemption is
reached through `cg.ir()` like every other op, each call site carrying the
`// SAFETY:` note that discharges its in-bounds obligation),
`axle_internal_lint`'s `alloca-outside-entry` rule (no `.alloca(`
outside `alloc/stack.rs`), and `axle_internal_lint`'s `panicking-downcast`
(no panicking `into_*_value()` / `into_*_type()` in production).

## Exhaustiveness — invariant

Expr/stmt dispatchers have **no** wildcard arm on `HirExprKind` / `HirStmtKind` / `HirCallTarget`. Adding a HIR variant breaks codegen compilation until handled.

Variants sema rejects upstream (`AsyncBlock` → E0701, `Lambda` → E0700)
reach `expr/stubs.rs`, which returns an `internal_err` — unreachable in
a sema-clean compile, firing only on a bypassed check. A statement kind
sema rejects upstream (`NestedItem::Type` → E0705) returns an `internal_err`
at its dispatcher arm; one sema lowers away contributes no arm at all —
`try (r : T = …) { … }` is desugared while lowering, so the HIR holds no
statement kind for it. Genuinely-unsupported
shapes that slip through (e.g.
`CastKind::Downcast` without RTTI, `HirCallTarget::Import`) return
`CodegenError::Unsupported { feature }` at their site; the
`axle_internal_lint` `unsupported-ratchet` watchdog caps those sites. Every path
is explicit, never silent.

## See also

- [`state-carriers.md`](state-carriers.md) — `ProgramCodegen` / `ModuleCg` / `EmitState`
- [`dispatch.md`](dispatch.md) — how dispatchers are organised
- [`../types/type-mapping.md`](../types/type-mapping.md) — Pass 1 detail
- `crates/3-codegen/axle_codegen_kernel/README.md` — the L0 kernel's own contract (R-09, `tools/watchdogs/check_l0_purity.sh`)
