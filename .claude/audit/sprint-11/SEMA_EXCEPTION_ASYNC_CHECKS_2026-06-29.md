# Sema — Exception, Async & Conformance Checks Audit

**Date:** 2026-06-29
**Branch:** feat/type-system-refonte
**Auditor:** concurrency agent (read-only, no edits)

---

## Scope

Four files under `crates/axle_sema/src/hir_checks/`:

| File | Total lines | Production lines (before `#[cfg(test)]`) |
|---|---|---|
| `exception_check.rs` | 520 | ~401 (test boundary line 402) |
| `async_check.rs` | 635 | ~252 (test boundary line 253) |
| `double_await.rs` | 461 | ~250 (test boundary line 251) |
| `trait_conformance.rs` | 417 | ~228 (test boundary line 229) |

Supporting docs read: `.claude/docs/sema/checks/exception-and-return.md`,
`range-and-double-await.md`, `.claude/docs/concurrency/async-world.md`,
memory "error model `!`/`?`/`catch`".

Pipeline stage: all four run in the **blocking-check sequence** (after `DropInsertion`,
before `async_lowering`) — they see the **natural** user-written bodies, not
the state-machine rewrite. This is correct per the spec.

---

## Résumé

| Severity | Count |
|---|---|
| S1 (crash / memory / miscompile) | 0 |
| S2 (logic bug / arch gap) | 4 |
| S3 (convention / debt / oversized) | 4 |
| S4 (naming / idiom) | 3 |
| Duplication | 2 |
| Doc/SSOT drift | 1 |
| File-size violations (CONV-017, production-lines cap) | 0 |

---

## Findings

### F-01 — S2 — `double_await.rs` `ForLoop` misses `init` and `update` traversal

**File:** `crates/axle_sema/src/hir_checks/double_await.rs:184-190`

```rust
HirStmtKind::ForLoop(fl) => {
    if let Some(cond) = &fl.condition {
        self.visit_expr(cond);
    }
    self.visit_loop_body(&fl.body);
    return;
}
```

`HirForLoopStmt` has three sub-nodes in addition to `body`:
- `init: Option<Box<HirStmt>>` — runs once, before the loop;
- `condition: Option<HirExpr>` — checked at the top of each iteration (visited above);
- `update: Option<HirExpr>` — runs at the bottom of every iteration.

The `DoubleAwait` visitor visits `condition` and `body` but **silently skips `init` and `update`**. The default `walk_hir_stmt` (see `axle_hir/src/visitor/visit.rs:141-152`) visits all four.

Two concrete gaps:

1. **Init gap** — `for (let f = fetch(); ; )`: if `f` is awaited in the loop body, that is a double-await (init consumed `f` once, body consumes it again), but the checker misses it because `fl.init` is never visited.

2. **Update gap** — `for (; c; t.join())`: the update calls `.join()` on a `Task<T>` handle on every iteration; the second iteration is a double-await on an already-drained promise. Not detected because `fl.update` is never visited.

For async bodies, E0721 (`await in loop`) independently rejects `await` inside any part of a `for` loop because `async_check.rs` uses `walk_hir_stmt` which covers all four sub-nodes. So E0721 fires correctly. The gap is specific to **sync functions with `Task<T>` handles** (`.join()`), where E0721 does not apply.

**Fix:** In the `ForLoop` arm, visit `fl.init` (as a stmt) and then replay `fl.update` as part of the loop-body replay — since `update` runs on every iteration, it should be treated like part of the body:

```rust
HirStmtKind::ForLoop(fl) => {
    if let Some(init) = &fl.init {
        self.visit_stmt(init);           // once, before the loop
    }
    if let Some(cond) = &fl.condition {
        self.visit_expr(cond);           // checked before first iteration
    }
    // Replay body + update together: both run per iteration.
    let body_and_update = |v: &mut Self| {
        v.visit_block(&fl.body);
        if let Some(upd) = &fl.update {
            v.visit_expr(upd);
        }
    };
    // Two passes over (body + update) to detect a re-consume on iteration 2.
    let saved = std::mem::replace(&mut self.awaited, self.awaited.clone());
    body_and_update(self);
    body_and_update(self);  // second pass fires E0510
    let _ = saved; // (awaited already advanced)
    return;
}
```

---

### F-02 — S2 — `trait_conformance.rs` `signature_matches` ignores `throws`

**File:** `crates/axle_sema/src/hir_checks/trait_conformance.rs:207-227`

`HirTraitMethod` carries `pub throws: Vec<HirType>` (confirmed at
`crates/axle_hir/src/program/type_def.rs:110`). `signature_matches` checks
param count, param types, and return type — but does **not** compare
`contract.throws` against the implementing method's `func.throws`.

A concrete class can satisfy a trait contract that declares `! IOException`
by providing a body that declares no throws at all, and the conformance
checker raises no E0029. At runtime, a call through the trait interface
produces an uncaught exception invisible to both sema and codegen.

The tests in the same file use `throws: Vec::new()` in every `contract(…)`
helper (line 311), so no existing test exercises this path.

**Compound effect with F-03 below**: even if a class correctly declares
the throws, `exception_check.rs` never checks call sites that go through a
trait-typed receiver (`HirCallTarget::TraitMethod` → `callee_fid` returns
`None`). The two gaps together make trait exceptions **completely
untracked**: neither the conformance side nor the call-site side enforces
the declared `! set`.

**Fix (conformance side):** Extend `signature_matches` to compare the
sorted (by type id) throws sets:

```rust
// after the return-type check:
let contract_throws: HashSet<_> = contract.throws.iter().collect();
let impl_throws: HashSet<_> = func.throws.iter().collect();
contract_throws == impl_throws
```

(The call-site side is a separate, larger design decision — see F-03.)

---

### F-03 — S2 — `exception_check.rs` silent on trait-method call sites

**File:** `crates/axle_sema/src/hir_checks/exception_check.rs:279`

```rust
HirCallTarget::TraitMethod { .. } => None,
```

The comment says: "A trait call has no single static callee — its
checked-throws clause is the union over implementors, resolved when the
dispatch table lands. No static signature to inspect here."

This is architecturally sound *if* the throws are tracked elsewhere, but
they are not:

- `HirTraitMethod::throws` carries the declared throws of the **contract**
  — the per-method signature the trait itself published.
- Every implementing method must (after F-02 is fixed) match that throws
  signature exactly.
- Therefore, at a call site `reader.read()` through a `Reader`-typed
  receiver, the callee's checked throws are exactly `Reader.read.throws` —
  retrievable from the `HirTypeDef::Trait { methods, .. }` without
  inspecting any concrete implementor.

**Impact today:** a user calling a trait method that declares `! IOException`
gets no E0005 — the exception propagates silently.

**Fix direction (design — à confirmer with @architect):** Extend `callee_fid`
to return the trait method's `throws` directly (or a new helper that returns
`&[HirType]` instead of a `FunctionId`), and check coverage against those
throws. No vtable lookup needed — the contract throws are on the trait def.

---

### F-04 — S2/CONV-035 — Spec doc says "name-based" coverage; code is id-based

**Files:**
- Spec: `.claude/docs/sema/checks/exception-and-return.md`, "Invariant" box
- Code: `crates/axle_sema/src/hir_checks/exception_check.rs:26-38`

The spec invariant box reads:

> **Invariant — name-based coverage ≡ id-based catch.** This check decides
> coverage by **name** (`HashSet<String>` of `extends`-chain names,
> `is_covered_chain`), while codegen decides *capture* by **TypeId**

The code's own `//!` says (lines 26-38):

> Coverage is decided by **`TypeId`**, aligned with codegen's catch dispatch
> (`HirProgram::catch_closure`, seeded by `hir_analyses::subclass_closure`).
> Keying on the id rather than the simple class name closes the
> cross-module aliasing hole.

The implementation confirms: `thrown_id_chain` returns `Vec<TypeId>`, and
`is_covered_chain` takes `&[TypeId]`. The `catch_stack` is `Vec<HashSet<TypeId>>`.
Coverage is id-based throughout. The spec doc describes the **old design**
that was replaced; it was not updated when the migration to id-based
coverage landed.

CONV-035: "Area doc updated in the SAME commit as the behaviour."
CONV-036: "The area-indexed docs must be accurate — a doc that lies is
worse than an absent one."

The erroneous "name-based" framing in the spec could mislead anyone
reasoning about the correctness of cross-module exception matching.

**Fix:** Update the invariant box in
`.claude/docs/sema/checks/exception-and-return.md` to read:

> **Invariant — id-based coverage ≡ id-based catch.** This check decides
> coverage by **`TypeId`** (the thrown class's `base` id-chain via
> `thrown_id_chain`/`is_covered_chain`), aligned with codegen's catch
> dispatch (`HirProgram::catch_closure`). The checked-family classification
> (`is_checked`) stays name-based because it gates only the lenient stdlib
> path and never decides catch coverage.

---

### F-05 — S3 — `exception_check.rs` dual base-chain walk per thrown exception

**File:** `crates/axle_sema/src/hir_checks/exception_check.rs:160-189`

In `check_callee_throws`, for each exception in the callee's `throws` set:

```rust
let id_chain = thrown_id_chain(self.program, thrown);      // walk 1
if !self.strict && !is_checked(&thrown_name_chain(self.program, thrown)) {  // walk 2
    continue;
}
```

`thrown_id_chain` and `thrown_name_chain` both traverse the same
`program.type_def(id).base` chain up to `MAX_INHERITANCE_DEPTH`. On a
callee that throws `N` exceptions each with depth `D`, this is `2 × N × D`
type-table lookups where `N × D` would suffice.

The same pattern appears in `check_throw` (lines 226-243): `thrown_name_chain`
called for `name_chain`, then `thrown_id_chain` for `id_chain`.

A single `thrown_chains` helper returning `(Vec<TypeId>, Vec<String>)` in
one pass halves the traversal. Given that exception checking runs over
every user function and that the strict model walks all callees, the saving
matters for programs with deep exception hierarchies.

**Proposed helper:**

```rust
fn thrown_chains(program: &HirProgram, thrown: &HirType) -> (Vec<TypeId>, Vec<String>) {
    let mut ids = Vec::new();
    let mut names = Vec::new();
    let mut cur = thrown.peel_class_id();
    for _ in 0..axle_common::limits::MAX_INHERITANCE_DEPTH {
        let Some(id) = cur else { break };
        ids.push(id);
        if let Some(name) = class_name(program, id) {
            names.push(name);
        }
        cur = match program.type_def(id) {
            HirTypeDef::Class { base: Some(b), .. } => Some(*b),
            _ => None,
        };
    }
    (ids, names)
}
```

---

### F-06 — S3 — `async_check.rs` walks every async body twice

**File:** `crates/axle_sema/src/hir_checks/async_check.rs:101-104`

```rust
if f.is_async && f.name != MAIN && !block_has_suspension(&f.body) {
    v.errors.push(SemanticError::async_without_await(f.span));
}
walk_hir_block(&mut v, &f.body);
```

`block_has_suspension` (lines 110-123) creates a temporary `Finder` visitor
and walks the entire body to check for any `Await`/`AwaitTimeout` node.
Then `walk_hir_block(&mut v, &f.body)` walks the same body a second time
with `AsyncRules`.

For large `async fn` bodies, this is O(2n) work. The `Finder` result is
thrown away; the same information could be accumulated as a boolean flag
during the `AsyncRules` pass itself, then a post-walk check could report
E0726 once.

Alternatively, replace `block_has_suspension` with a `has_suspension: bool`
field on `AsyncRules` that is set to `true` the first time an
`Await`/`AwaitTimeout` node is visited, and emit E0726 after the body walk
if `!has_suspension`. This collapses two passes to one.

---

### F-07 — S3 — `double_await.rs:visit_loop_body` comment should explain the replay invariant more fully

**File:** `crates/axle_sema/src/hir_checks/double_await.rs:116-123`

```rust
fn visit_loop_body(&mut self, body: &axle_hir::HirBlock) {
    self.visit_block(body);
    self.visit_block(body);
}
```

The comment (lines 117-121) explains the two-pass replay reasoning, but only
from the perspective of the first call recording and the second detecting
re-consumes. It does not explain the `reported` dedup interaction: without
the `(TaskKey, span-start, span-end)` dedup, a genuine sequential
double-await in the body (which fires on the first pass at iteration 2)
would also fire again on the second pass (iteration 3), doubling the
diagnostic. The dedup's role in the correctness of the replay strategy is a
key invariant worth calling out inline.

Not a bug; a readability improvement to prevent future maintainers from
removing the `reported` set thinking it is redundant.

---

### F-08 — S3 — `async_check.rs:handle_type_is_portable` doc note gap

**File:** `crates/axle_sema/src/hir_checks/async_check.rs:46-82`

The function comment says it "mirrors the cases the codegen
`thunk::widen_value_to_i64` ↔ `await_op::narrow_i64_to_hir_type` round-trip
handles". This is a CONV-001-adjacent concern: sema is duplicating a
portability decision that codegen also encodes. If the codegen widen/narrow
set diverges from `handle_type_is_portable`, we get an E0729-clean program
that miscompiles (sema said "portable", codegen panics on `into_int_value`).

The function is the right place (sema gates before codegen sees it), but
there is no mechanical linkage that would break a build if codegen added a
new portable type without updating `handle_type_is_portable`. The current
test `test_handle_type_is_portable_matches_round_trip_set` at line 609 lists
expected portables/non-portables; it is a snapshot, not a derived check.

**Recommendation (à confirmer):** Add a comment that explicitly names the
codegen file and function (`hir_codegen/concurrency/thunk.rs::widen_value_to_i64`)
so a reviewer touching the codegen side knows to update the sema predicate.
A compile-time link (e.g. a shared const table) would be stronger but
requires a cross-layer data structure.

---

### F-09 — S4 — `exception_check.rs:type_is_throwable` name misleads

**File:** `crates/axle_sema/src/hir_checks/exception_check.rs:252-257`

```rust
fn type_is_throwable(&self, ty: &HirType) -> bool {
    match ty.peel_class_id() {
        Some(id) => self.program.class_is_throwable(id),
        None => true,    // ← returns true for i32, bool, tuple, …
    }
}
```

The function is named `type_is_throwable`, which reads as "this type can
be thrown". But for `i32`, `bool`, or a `Tuple`, it returns `true` even
though those types are not throwable. The documented intent is: "the check
only fires on CLASS types that fail throwability; non-class types are handled
elsewhere." The inverted sense makes the callers' `!type_is_throwable(ty)`
guard surprising ("not throwable" actually means "is a non-class").

A clearer name: `should_check_throwability(ty)`, or the function's name
stays but the `None => true` branch is documented with a one-line invariant
comment:

```rust
// Non-class types are not catchable/throwable; the type system
// handles those before this check runs. Return `true` so the
// `!type_is_throwable` caller's filter does not fire on non-classes.
None => true,
```

---

### F-10 — S4 — `trait_conformance.rs:390` magic `+ 4` offset unexplained

**File:** `crates/axle_sema/src/hir_checks/trait_conformance.rs:390`

```rust
let count = axle_common::limits::MAX_INHERITANCE_DEPTH + 4;
```

The `+ 4` ensures the test builds more direct parents than `MAX_INHERITANCE_DEPTH`,
to verify the closure is not truncated by the pop budget. The value 4 is a
minimum margin — any value ≥ 1 would do. The comment above says "more direct
parents than the old `MAX_INHERITANCE_DEPTH` pop budget", but does not explain
why 4 specifically. Replace with a named constant or a comment:

```rust
// Add a buffer beyond the depth cap to verify the closure walk
// is not accidentally truncated at MAX_INHERITANCE_DEPTH.
const EXTRA: usize = 4;
let count = axle_common::limits::MAX_INHERITANCE_DEPTH + EXTRA;
```

---

### F-11 — S4 — `double_await.rs:visit_expr_post` call in `Await` arm is dead-code-adjacent

**File:** `crates/axle_sema/src/hir_checks/double_await.rs:216`

```rust
HirExprKind::Await(a) => {
    self.visit_expr(&a.future);
    // … record / check …
    self.visit_expr_post(expr);   // ← DoubleAwait does not override visit_expr_post
}
```

`DoubleAwait` does not override `visit_expr_post`, so the default (no-op) is
called. The call is harmless — it follows the `HirVisit` dual-hook protocol —
but it will confuse a reader who searches for the corresponding override.
Either add a comment ("// post-order hook; no-op for this visitor but
preserves dual-hook protocol") or drop it since the `Await` arm is the full
override and no post-order aggregation is needed here.

---

## Doublons (code duplication)

### D-01 — `thrown_name_chain` / `thrown_id_chain` (exception_check.rs:295-335)

The two functions are structurally identical — they share the same
`for _ in 0..MAX_INHERITANCE_DEPTH` loop, the same `peel_class_id` seed,
and the same `type_def(id).base` descent. The only difference is collecting
`String` (class names) vs `TypeId`s. See F-05 for the proposed merger.

### D-02 — `check_class_against_trait` / `class_satisfies_trait` inner loop (trait_conformance.rs)

Both functions call `collect_trait_closure`, iterate over the resulting
`Vec<TypeId>`, and for each trait call `resolve_class_method` + check the
result. `check_class_against_trait` pushes errors; `class_satisfies_trait`
returns a bool. A shared helper

```rust
fn iter_class_trait_violations(
    program: &HirProgram,
    class_id: TypeId,
    iface_id: TypeId,
    mut on_violation: impl FnMut(&str, &HirTraitMethod, Option<&HirFunction>),
) { … }
```

would eliminate the duplication while keeping both public entry points.

---

## Fichiers trop longs / découpage

No CONV-017 violation. All four files have production code (before the
`#[cfg(test)]` boundary) well under the 450-line cap:

| File | Production lines | Cap | Status |
|---|---|---|---|
| `exception_check.rs` | ~401 | 450 | OK (within 50) |
| `async_check.rs` | ~252 | 450 | OK |
| `double_await.rs` | ~250 | 450 | OK |
| `trait_conformance.rs` | ~228 | 450 | OK |

The large raw totals (635, 520, 461, 417) are driven by inline test modules,
which `check_file_lengths.sh` correctly excludes via `tools/lib/test_boundary.sh`.

**Informational:** `exception_check.rs` at ~401 production lines is the
closest to the cap. If the F-05 helper is extracted or the file grows with
future exception families, revisit a split along the
"callee-throws check" / "throw-stmt check" / "catch-target check" axis.

---

## Centralisation/SSOT

### SSOT-01 — E0xxx codes are correctly centralised

All error codes used by the four files (`E0005`, `E0001`, `E0510`, `E0721`–`E0729`,
`E0026`, `E0029`, `E0609`) are declared in
`crates/axle_sema/src/error/code.rs` and are stable (exhaustive
`error_code_wire!` macro). No inline string codes found.

### SSOT-02 — Diagnostic messages are correctly centralised

All `SemanticError::*` factories live in `crates/axle_sema/src/error/msg/`:
- Exception-related: `msg/exception.rs`
- Async-rules: `msg/async_rules.rs`
- Concurrency (E0509/E0510/E0719/E0728/E0729): `msg/concurrency.rs`
- Conformance: called via `oop.rs` factories (`class_missing_trait_method`,
  `trait_method_signature_mismatch`, `throwable_implements_trait`)

No multi-line `format!(` at diagnostic sites was found. CONV-008 honoured.

### SSOT-03 — `MAX_INHERITANCE_DEPTH` usage is correct

Both `thrown_name_chain` and `thrown_id_chain` use
`axle_common::limits::MAX_INHERITANCE_DEPTH` as the loop cap
(lines 301, 326). No local redefinition. CONV-007 honoured.

### SSOT-04 — ABI symbol names not hardcoded in these files

None of the four files reference `axle_thread_*` or `axle_coro_*` symbols
directly. Concurrency ABI is in `axle_common::abi`. CONV-005 honoured.

### SSOT-05 — `MAIN` constant sourced from `axle_common::abi::fn_name`

`async_check.rs:33` imports `use axle_common::abi::fn_name::MAIN;` and uses
it at line 96. Correct — no inline `"main"` literal in production code.

---

## Synthèse priorisée

### Priorité 1 — Correct immédiatement (S2 bugs)

| ID | Fichier | Description |
|---|---|---|
| F-01 | `double_await.rs:184-190` | ForLoop skips `init` (stmt) and `update` (expr) — double-await on Task handles in C-style for loops goes undetected |
| F-02 | `trait_conformance.rs:207-227` | `signature_matches` ignores `contract.throws` — class can implement a trait contract with a different error set silently |
| F-03 | `exception_check.rs:279` | `TraitMethod` callee always returns `None` — throws declared on trait contracts are never enforced at call sites (design gap, needs @architect) |

### Priorité 2 — Documentation/SSOT (CONV-035/036)

| ID | Fichier | Description |
|---|---|---|
| F-04 | `exception-and-return.md` + `exception_check.rs` | Spec doc says "name-based coverage"; code is id-based — doc is stale, fix in same commit |

### Priorité 3 — Performance/simplification (S3)

| ID | Fichier | Description |
|---|---|---|
| F-05 | `exception_check.rs:293-335` | Dual O(depth) base-chain walk per thrown exception — merge into single helper |
| F-06 | `async_check.rs:101-104` | Every async body walked twice (`block_has_suspension` + `AsyncRules`) — fuse into one pass |
| D-01 | `exception_check.rs` | `thrown_name_chain` / `thrown_id_chain` structural duplication |
| D-02 | `trait_conformance.rs` | `check_class_against_trait` / `class_satisfies_trait` inner loop duplication |

### Priorité 4 — Idiom / clarté (S3/S4)

| ID | Fichier | Description |
|---|---|---|
| F-07 | `double_await.rs:116-123` | `visit_loop_body` replay comment missing dedup invariant explanation |
| F-08 | `async_check.rs:46-82` | `handle_type_is_portable` has no mechanical link to the codegen widen/narrow table |
| F-09 | `exception_check.rs:252-257` | `type_is_throwable` misleading name (returns `true` for non-class types) |
| F-10 | `trait_conformance.rs:390` | Magic `+ 4` offset unexplained |
| F-11 | `double_await.rs:216` | `visit_expr_post` no-op call in `Await` arm needs comment |

---

*End of audit.*
