---
name: axle-hunt-sema-lowering
description: "Bug-hunt map of the AST→HIR half of sema — `hir_builder` (scopes, type resolution, narrowing, stdlib class synthesis and generic monomorphisation, visibility), `hir_checks` (ownership, flow, exceptions, traits, ffi, concurrency, constructor field init) and the diagnostics machinery (`error/`, `assignability/`, `int_eval`, which sit in `axle_sema_base`). Where a construct is lowered twice or not at all, a scope or narrowing frame leaks, an instance identity collides, or a check cascades. Use when auditing or changing lowering, a check, or a diagnostic."
---

# Hunting in sema lowering and checks

Part of `axle-guide-bug-hunt`. This is where user source becomes HIR and where the first
verdicts on it are taken. Nothing downstream can recover a fact lowering got wrong, and a
`HirExprKind::Error` that reaches codegen is a compiler bug, not a user error.

## The region

- `hir_builder/`: `ctx/` (the `LowerCtx` carrier, scope doors, generics state), `expr/`, `stmt/` (blocks, loops, `var_decl`, `return`, defer, destructuring), `function/`, `type_def/`, `types/`, `narrowing/`, `bounds/`, `annotation/`, `visibility/`, `stdlib_class/` (synthesis and `instantiate/`), `synthesis/`, `pre_passes/`, `tables/`.
- `crates/2-sema/axle_sema_passes/src/hir_checks/{ownership, flow, exceptions, traits, types, ffi, concurrency, ctor_field_init}`.
- `crates/2-sema/axle_sema_base/src/{error, assignability, int_eval}`: the codes, the `msg/*` factories, the assignability rules and the literal-integer evaluator.

## Read first

- @docs/internal/sema/lowering/ast-to-hir-contract.md, @docs/internal/sema/lowering/lower-ctx.md, @docs/internal/sema/lowering/type-resolution.md, @docs/internal/sema/lowering/stdlib-generic-monomorphisation.md, @docs/internal/sema/lowering/stdlib-class-synthesis.md
- @docs/internal/sema/checks/ (ownership, flow-reachability, exception-and-return, unsafe-gate, visibility, borrow-escape, closeable, range-and-double-await) and @docs/internal/sema/typing/
- @docs/internal/errors/README.md and `axle-guide-diagnostic` for the diagnostic rules.

## Relations worth knowing (discovered, not assumed)

- **`LowerCtx` is the one carrier**; scope pushes and pops go through its doors (`with_scope`, `with_unsafe`, `with_proven_non_null`, `with_narrowed_guard`). A manual push without its pop on an early return leaks a frame into the next sibling — the doors exist so a `?`/early-return cannot skip the restore.
- **Narrowing is frame-scoped**: `NullScope` / `TypeScope` push a frame on every `if`/`while`/`match`-arm body and pop on exit. A reassignment inside a nested frame must clear the proof in the **outer** frame that established it; loop back-edges are the dangerous case.
- **Generic instances are minted, cached and named**: `stdlib_class::instantiate` keys its caches by `(template, concrete-arg identity)`. `HirType` is neither `Eq` nor `Hash`, so `InstantiationKey` uses the derived `Debug` text as the canonical form — fragile against any `Debug` change or a float payload. A synthesized stdlib exception class resolved twice gets **distinct `TypeId`s**, which is why a by-`TypeId` throws-coverage check misfires; compare by name or canonicalise first.
- **Inline gates**: the `unsafe` checks (E0707/E0708/E0787) run *during* lowering via `ctx.in_unsafe()`; there is no later pass to catch an access lowered through a path that forgot to ask. Every new raw or unchecked surface must ask at its single door.
- **`unsafe { … }` that declares nothing is spliced** into the enclosing statements (`lower_unsafe_block`); one that owns a binding keeps its block. A new statement kind that can sit inside `unsafe` must be considered by `owns_scope_state`.
- **For-of bindings are phi-bound** and mint a `LocalId` with no `HirLocal`: `f.locals` has holes.
- **The pipeline tables are data** (`axle_sema_passes/src/pipeline/checks_schedule.rs`): a check added to the table but not to the tier discipline (`axle-hunt-sema-passes`) is silently mis-scheduled.

## How a bug is born here

- A construct has two lowering paths (declared vs synthesized, generic vs instantiated, method vs static, stdlib vs user) and one of them forgets a stamp, a scope, a release, or a span.
- An error is reported and lowering continues with a fabricated value whose type later produces a second, misleading error (cascade) — or `HirExprKind::Error` flows on to codegen.
- A dead-code or unreachable diagnostic (`E0021`) computed from the AST disagrees with the terminator set the lowering actually used.
- Visibility, trait conformance, or exception-coverage decided on a name that is not unique after monomorphisation.
- A literal evaluated in `int_eval` at the wrong width or with silent wrap where the language says it errors.
- Destructor synthesis (`synth_destructors`) that releases a field the constructor did not initialise on a throwing path (`ctor_field_init`).

## Census

- `Grep` `_ =>` over `HirExprKind|HirStmtKind|HirType|StatementKind|ExpressionKind` in this region.
- `Grep` `\.push\(\)|\.pop\(\)` on scope stacks outside the doors in `ctx/scope_doors.rs`.
- `Grep` `HirExprKind::Error|make_error` — every site must have emitted a diagnostic first.
- `Grep` `Span::dummy|unwrap\(\)|expect\(` in production.
- `Grep` `format!\(` near `SemanticError` — messages belong in `error/msg/*`.
- `Grep` `in_unsafe\(\)` — the list of gated surfaces; compare with every raw/unchecked intrinsic.

## Tests to grow

`compile_fail` samples with their codes for every refusal (the code is part of the contract); `axle_sema/tests/pipeline/` cases that lower a real source and read the HIR (not hand-built trees — those only prove agreement with your model of sema); a test per scope door that an early return restores the frame; instance-identity tests (`ArrayList<File>` vs `ArrayList<Socket>`, the same instance requested from two scopes); a cascade test (one mistake, one error).

## Reports

`.claude/audit/sema/HIR_BUILDER_<subfolder>_<subject>_<date>.md` (`expr`, `stmt`, `narrowing`, `stdlib_class`, …), `…/HIR_CHECKS_<subfolder>_…`, `…/SEMA_ERROR_…`.
