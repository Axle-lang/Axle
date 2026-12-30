# Codegen pipeline — 3 passes

**What.** The sequence codegen runs over one `HirProgram`: three passes that
declare types, declare functions and emit bodies, then a post-link stage that
folds in the runtime bitcode, prunes and attributes the module, and verifies it.

**Why.** Declarations come before bodies so every body can refer to any type or
function by a stable id; the freeze between them makes that id table immutable
while bodies are emitted.

**How.** Read the diagram below top to bottom; each pass is a Rust function, and
the sections that follow describe each one.

`ProgramCodegen::compile` (`axle_codegen_lowering/src/ctx/compile_passes.rs`)
runs three passes on the immutable HIR. Errors **accumulate** across
passes — a single bad type declaration does not hide later
function-signature errors. The declaration passes (1 + 2) both run
before any bail; body emission (pass 3) is reached only when both
declaration passes are clean.

`prepare_user_module` (`compiler/pipeline.rs`) drives the module build.

- It admits the target (`admit_target`), then calls `prepare_admitted_module`.
- That function lowers the HIR (`lower_admitted_module`, the three passes) and then works on the module in this order:

1. pin the target triple, then the relocation flags (`machine::pin_reloc_flags`);
2. fold in the extra bitcode blobs by need (`fold_foreign_code`; the CLI passes
   the stdlib and the runtime through `with_extra_bitcode`), then the native
   hot leaves ([`bitcode-fold.md`](bitcode-fold.md));
3. when allocation counting is on, redirect the allocator symbols;
4. prune dead externals;
5. when stdlib bitcode was merged, internalize, hold the vector math kernels, and run a standalone `globaldce`
   at every level, so no dead stdlib body reaches the pass pipeline or object
   emit;
6. stamp the stack probe (`post_link::stamp_stack_probes`) on every definition
   for a target whose task stacks grow on a fault, and an unwind table
   (`post_link::stamp_unwind_tables`) on every definition of every target;
7. rename the producer, and on Linux give each definition its own section
   (`post_link::apply_section_partitioning`);
8. verify the module (`verify_module`), so every user-facing emit (binary /
   ir / object / asm) fails here on invalid-but-linkable IR instead of as an
   opaque pass-manager or lld error, or a silent `-O0` miscompile.

The finished module is the one stamping point: the declaration plan carries
neither attribute, and a synthesised thunk or a folded blob body never meets
it. See [`../optimization/attrs-fn.md`](../optimization/attrs-fn.md).

After the `default<O…>` pipeline runs, `post_link::normalize_module_attrs`
re-asserts two invariants LLVM's inference can contradict:

- the entry point is not `cold`;
- a body with no EH pad carries no personality, because Axle's polling
  exception model emits no `invoke` / `landingpad`.

It never strips `noreturn`: the attribute is a fact about the body, so a
never-returning function keeps it. See
[`../optimization/attrs-fn.md`](../optimization/attrs-fn.md#invariants-re-asserted-on-the-finished-module).
The per-level pass pipeline is in [`../optimization/overview.md`](../optimization/overview.md).

`compile_hir_to_bitcode` (`compiler/emit.rs`), the emitter the stdlib and runtime
builds use, skips the fold and the layout pin. It stamps the probes and unwind
tables itself, verifies the module, runs the pass pipeline, and only then
publishes the blob. A blob is therefore verified at its source module, not as a
downstream `merge_bitcodes` `Invalid record`.

```text
ProgramCodegen::compile(hir)
        │
        ▼
  Pass 1 — decl_types::declare_all           errors accumulate,
        │   (topo order on struct → struct)   no bail
        ▼
  Pass 2 — functions::declare                 errors accumulate,
        │   (signature + linkage + LLVM attrs)  no bail
        ▼
  ── both declaration passes clean? ──┬─ no ──▶ return accumulated errors
        │ yes                        │
        ▼                            (never reaches pass 3)
  TypeIndices::compute(hir) + mcg.freeze()     locks mcg.functions
        │
        ▼
  Pass 3 — functions::emit_body (per fn)
        │   skipped: native decls, template bodies, bodies another unit owns
        │   1. fresh EmitState
        │   2. entry block
        │   3. bind params (alloca + store)
        │   4. stmt::dispatcher / expr::dispatcher
        │   5. emit_function_exit chain
        ▼
  shared_state::define_owned (binary-owner unit only)
        ▼
     LLVM Module ──▶ module.verify() ──▶ optimize / emit
```

A bad type declaration in pass 1 does not hide a bad function signature in
pass 2 — both run to completion before either error set is inspected; only a
clean pair of declaration passes reaches pass 3, since body emission indexes
`mcg.functions` by the frozen `FunctionId` table pass 2 built.

## In the code

| Step | File | Entry point |
|---|---|---|
| Run the three passes | `crates/3-codegen/axle_codegen_lowering/src/ctx/compile_passes.rs` | `compile` |
| Pass 1, types | `crates/3-codegen/axle_codegen_lowering/src/types/decl_types.rs` | `declare_all` |
| Pass 2, signatures | `crates/3-codegen/axle_codegen_lowering/src/functions/declare.rs` | `declare` |
| Pass 3, bodies | `crates/3-codegen/axle_codegen_lowering/src/functions/emit_body.rs` | `emit_body` |
| Post-link and verify | `crates/3-codegen/axle_codegen/src/compiler/pipeline.rs` | `prepare_admitted_module` |

## Pass 1 — declare types

`decl_types::declare_all` works in two phases:

1. every user type gets an **opaque** named LLVM struct, so any `User(TypeId)`
   resolves even before its layout is known (mutually recursive types work);
2. each struct body is then set, in `body_order`: a type that stores a child
   **by value** comes after that child, because LLVM cannot size a struct that
   holds an opaque one.

```
struct A { b: B }    // A stores B inline: B's body is set first
struct B { x: i32 }
```

Pointer fields need no ordering. `body_order` is a depth-first walk over the
inline (by-value) edges only. After the bodies, `declare_all` refuses a program
whose tagged classes derive the same runtime tag
(`refuse_colliding_rtti_tags`, see [`../types/rtti-tag.md`](../types/rtti-tag.md)).

## Pass 2 — declare functions

`functions::declare` turns each `HirFunction` into an LLVM `Function` with:
- The right signature (params + return)
- The linkage: `internal` for a user function when the internal-linkage default
  is on, except native declarations, `extern "C"` exports and the program entry
  (`main`), which stay external so the linker can see them
- LLVM attributes derived from sema analyses (purity, may_throw, termination → `memory()`, `nounwind`, `mustprogress`, …)

Pass 2 does not fill the class tables. Once both declaration passes are clean,
`TypeIndices::compute(hir)` (`crates/0-base/axle_hir/src/query/lookup/indices.rs`)
builds `constructors`, `class_bases` and `class_by_name` for `new`,
`super(...)` and `self` lowering, and only then does `mcg.freeze()` lock
`mcg.functions`: no new user fn can be declared after the freeze.

## Pass 3 — emit bodies

`functions::emit_body` runs for each function that carries a body.

Pass 3 skips native declarations (`extern "C"` symbols implemented in Rust), generic template bodies, which sema stamps with `is_template_body` (`units::emits_a_body`), a function sema stamped unreached, whose body it dropped ([`reach`](../../sema/transforms/reach.md)), and any body another codegen unit owns (`opts.unit.bodies`).

Pass 2 still declared every signature of a skipped body, so a call to it lowers against a `declare` the linker resolves.

1. Create the entry block and bind parameters (`bind_params`)
2. Dispatch the body through the exhaustive `stmt::dispatcher` / `expr::dispatcher`
   (see [`dispatch.md`](dispatch.md))
3. Run the `emit_function_exit` chain (`exit/clean.rs`) on every clean exit edge:
   `cleanup::steps::emit`, which runs the
   pending cleanups (`synchronized` unlocks), the owned-FFI-string frees, the
   frees of caught exception objects, and the arena rewind; then the profiler
   exit hook; then the alloca-lifetime closes; then the terminator (`ret` /
   `unreachable`, or `__axle_exit` for `main`).

A source `defer` and a `finally` are not steps of the chain: `hir_passes::drop_insertion` has
already written their bodies into the HIR ahead of the exit, interleaved with the
scope's releases.

## The IR kernel — `cg.ir()`

Every lowerer emits through `axle_codegen_llvm_kernel::ir::FnBuilder`, acquired with
`cg.ir()`. The LLVM kernel refuses the invalid-IR shapes that only `module.verify()`
would otherwise catch, as typed `IrError::Shape` errors in every build profile.
Its doors, the φ type-state, the element-address proof and the regions are in
[`ir-kernel.md`](ir-kernel.md).

## Exhaustiveness — invariant

Expr/stmt dispatchers have **no** wildcard arm on `HirExprKind` / `HirStmtKind` / `HirCallTarget`. Adding a HIR variant breaks codegen compilation until handled.

A statement kind sema rejects upstream (`NestedItem::Type` → E0705) returns an `internal_err` at its dispatcher arm — unreachable in a sema-clean compile, firing only on a bypassed check; one sema lowers away contributes no arm at all — `try (r : T = …) { … }` is desugared while lowering, so the HIR holds no statement kind for it.

Genuinely-unsupported shapes that slip through (e.g. `CastKind::Downcast` without RTTI, `HirCallTarget::Import`) return `CodegenError::Unsupported { feature }` at their site; the `axle_internal_lint` rule `unsupported-ratchet` holds the count of those sites to a baseline. Every path is explicit, never silent.

## See also

- [`state-carriers.md`](state-carriers.md) — `ProgramCodegen` / `ModuleCg` / `EmitState`
- [`ir-kernel.md`](ir-kernel.md) — the IR kernel behind `cg.ir()`
- [`dispatch.md`](dispatch.md) — how dispatchers are organised
- [`bitcode-fold.md`](bitcode-fold.md) — the fold in step 2
- [`../types/type-mapping.md`](../types/type-mapping.md) — the `Repr` each type maps to in pass 1
- `crates/3-codegen/axle_codegen_llvm_kernel/README.md` — the kernel's own contract (R-09, `tools/watchdogs/check_l0_purity.sh`)

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `CastKind::Downcast` lowering | Refused with `Unsupported`: no RTTI tag check is emitted | `expr/casts.rs` and `expr/rtti.rs` |
| `HirCallTarget::Import` lowering | Refused with `Unsupported`: the target is resolved at link time and has no body here | `expr/calls.rs` (the `Import` arm) |
