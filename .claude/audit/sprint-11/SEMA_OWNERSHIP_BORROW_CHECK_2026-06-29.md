# Sema — Ownership & Borrow/Escape Checks Audit

**Date:** 2026-06-29

**Scope:** the sema ownership & borrow-checking subsystem —
`crates/axle_sema/src/hir_checks/ownership/`:

- `borrow_escape.rs` (E0513 — second-class borrows)
- `flow/mod.rs`, `flow/state.rs`, `flow/tracker.rs`, `flow/diagnostics.rs`
- `flow/walk/mod.rs`, `flow/walk/expr.rs`, `flow/walk/stmt.rs`, `flow/walk/branches.rs`
- `mutate.rs` (E0281), `mod.rs` (entry)
- supporting helper `hir_builder/util/root_binding.rs`

Cross-checked against `.claude/docs/sema/checks/ownership.md`,
`sema/checks/borrow-escape.md`, `memory/ownership/flow-lattice.md`,
`memory/ownership/keywords.md`, and the HIR helpers in
`axle_hir/src/expr/project.rs` (`as_control_flow` / `for_each_branch` /
`as_place`), `axle_hir/src/ty/mod.rs` (`HirType`), and the method-lowering
in `axle_sema/src/hir_builder/expr/dispatch/calls/method.rs`.

This subsystem *is* the memory-safety frontier: it is the only thing
between a `borrowed`/`own` annotation and a use-after-free / dangling
pointer in the produced binary. The audit weighted soundness above all.

---

## Résumé

| Sév. | Count | One-line |
|---|---|---|
| **S1** (dangling / memory / miscompile) | **2** | borrow escapes via value-`Block` tail; `meet` Consumed×Consumed panics / resurrects a moved binding |
| **S2** (logic / arch) | **2** | `is_escapable_ref` omits `Array`; `apply_lvalue_write` resurrects a `borrowed` param to `LiveOwned` |
| **S3** (convention / debt / oversized) | **5** | branch clone-and-meet duplicated ×6; inconsistent per-arm local-forget; E0281 misses method mutation (doc drift); local `MAX_LOOP_ITERS`; flow not truncated at `return` |
| **S4** (naming / idiom) | **2** | `Span::dummy()` in a non-test helper file; magic env-var string |

**Verified-clean (investigated, not a bug):**
- Method/ctor argument↔param alignment in `apply_call_consume` (the
  suspected off-by-one) — confirmed aligned: `args[0]` *is* the receiver
  and `params[0]` *is* `self` (`method.rs:175-179`, `function.rs:108-111`).
- No `.unwrap()` / `panic!` / `todo!` in production paths (the lone
  `pop().unwrap_or_default()` in `walk/mod.rs:36` is safe; `unwrap` only
  in `#[cfg(test)]`).
- File sizes: every file is **under** the CONV-017 450-production-line
  cap once inline test modules are excluded (details in §"Fichiers trop
  longs").

**Headline:** two independent S1 holes let a memory-safety violation
through the front-end — one is a *missed* diagnostic (silent), the other
is a *compiler panic in debug builds* plus a silent unsoundness in
release. Both are reachable from ordinary surface code.

---

## Findings

### S1-1 — `borrow_escape`: a borrow returned through a value-`Block` tail escapes E0513 undetected

**File:** `hir_checks/ownership/borrow_escape.rs:189-195` (`flag_if_returned`),
interacting with `axle_hir/src/expr/project.rs:90-98` / `:191-208`
(`as_control_flow` / `for_each_branch`).

`flag_if_returned` destructures a control-flow return position into its
branches:

```rust
fn flag_if_returned(&mut self, expr: &HirExpr) {
    if let Some(cf) = expr.as_control_flow() {
        cf.for_each_branch(|sub| self.flag_if_returned(sub));
        return;                       // <-- early return
    }
    self.flag_if_borrow(expr, "returned");
}
```

`as_control_flow()` returns `Some(ControlFlowRef::Block(b))` for a
`HirExprKind::Block`, **but `for_each_branch` is a deliberate no-op for
`Block`** (`project.rs:205` — `ControlFlowRef::Block(_) => {}`). So when
the returned expression is a value-block, `flag_if_returned` calls
`for_each_branch` (does nothing) and then hits the `return` — the block's
tail is never tested as a return position.

The module doc (`borrow_escape.rs:26-28`) and `borrow-escape.md` claim
this is safe because "the block's own tail is a `visit_expr` covered by
the store positions." **That justification is incorrect.** The generic
`HirVisit` walk reaches the block tail through `visit_expr`, but
`BorrowEscapeVisitor::visit_expr` only flags **stores**
(`Assign`/`Compound` into `Field`/`Index`/`Deref`, lines 243-279). A bare
tail expression that *is the return value* is neither an `Assign` nor a
store — it is read as an ordinary `Param`/`Local` expression, which
`visit_expr` ignores. The borrow therefore escapes with no E0513.

Reachable shapes (the implicit-tail and explicit-return forms the check
explicitly promises to cover, `borrow_escape.rs:16-22`):

```axle
fn f(b : Box) : Box { { b } }          // tail is a value-Block → MISS
fn g(b : Box) : Box { return { b }; }  // Return(Block) → MISS
```

This is the exact dangling-borrow hole the check exists to close. Note
the doc at `borrow_escape.rs:27` even lists "a value block" among the
control-flow forms it claims to destructure, contradicting the
`Block => {}` reality at `project.rs:205`.

**Severity:** S1 — a `borrowed` reference outlives its owner with no
diagnostic; the produced binary holds a dangling pointer.

**FIX:** in `flag_if_returned`, special-case `ControlFlowRef::Block` (or
match `HirExprKind::Block` directly) and recurse into `block.result`
(and, if present, into the tail of a non-empty block) as a return
position — `for_each_branch` cannot do it because a Block tail is not a
*runtime branch*. Add a `compile_fail` sample
(`return_borrow_via_block_tail.axle`) to lock it (CONV-034). Confirm
whether surface Axle admits a block in value/return position
*(à confirmer — even if rare, the stated guarantee covers it)*.

---

### S1-2 — flow `meet`: `Consumed × Consumed` (distinct spans) hits the "unreachable" arm — debug panic + release-mode resurrection of a moved binding

**File:** `hir_checks/ownership/flow/state.rs:80-132` (`State::meet`).

The lattice `meet` enumerates merge cases and ends with a catch-all that
*assumes* the only construction-reachable distinct-readable pair is
`LiveOwned × LiveBorrow`:

```rust
(Some(a), Some(b)) => {
    debug_assert!(
        matches!((a, b),
            (BindingState::LiveOwned, BindingState::LiveBorrow)
          | (BindingState::LiveBorrow, BindingState::LiveOwned)),
        "ownership lattice meet hit an unreachable pair: {a:?} × {b:?}"
    );
    BindingState::LiveBorrow
}
```

`BindingState` derives `PartialEq`, and `Consumed { at }` / `Dropped { at }`
/ `MaybeConsumed { at }` carry a `Span`. Two branches that consume the
**same binding at two different call sites** produce
`Consumed { at: s1 }` and `Consumed { at: s2 }` with `s1 != s2`. Tracing
that pair through the arms:

- `a == b` → **false** (spans differ);
- `Consumed + readable` arms → false (the other side is also `Consumed`,
  not readable);
- `Dropped` arms → false;
- `MaybeConsumed` arms → false;
- `None` arms → false;
- → falls into the catch-all → `debug_assert!` **fires** (the pair is
  `Consumed × Consumed`, not the expected `LiveOwned × LiveBorrow`).

Consequences:
- **Debug / test builds** (`debug_assertions` on — the default `cargo
  build` profile and all `cargo test`): the compiler **panics** while
  analysing the program. A compiler panic from ordinary user code
  violates the spirit of CONV-023 ("no crash with no user diagnostic").
- **Release builds:** the assert is compiled out; `meet` returns
  `LiveBorrow`, i.e. it **resurrects a fully-moved binding as a live
  borrow**. A later read of that binding sees `is_readable() == true`
  (`state.rs:42-44`) → the **use-after-move is silently missed**; a later
  `own`-transfer instead trips `own_from_borrow` → the user gets a
  *wrong* diagnostic (E0504) for what is really a double-move (E0501).

Reachable shapes (both common):

```axle
if c { consume(own x) } else { consume(own x) }  // both arms move x
use(x)                                            // should be E0501; panics/misses

consume(own x)
while (c) { consume(own x) }                      // entry & body both Consumed → meet panics
```

The bug sits on the hottest path of the analysis — every diverging
control flow funnels through `meet`, and "moved on both arms" is a
textbook pattern.

**Severity:** S1 — both a compiler panic (debug) and a silent
ownership-soundness hole (release) that lets a double-move / use-after-move
reach codegen, risking a double-free in the binary.

**FIX:** add an explicit arm before the catch-all that merges two
non-readable equal-kind states by keeping one (e.g. `Consumed × Consumed
→ Consumed`, preferring the earliest `at` for the diagnostic). The
cleanest formulation: compare on the *kind* (ignore the `Span` payload)
when deciding equality, then pick a representative span. Keep the
catch-all `debug_assert!` only for the genuinely-impossible
`LiveOwned × LiveBorrow` residue. Add an invariant test in
`flow/state.rs` (`meet_consumed_both_branches_stays_consumed`) and a
`compile_fail` sample exercising the `if/else` double-move.

---

### S2-1 — `is_escapable_ref` omits `HirType::Array` (and `Function`/`Task`/`Future`) — a pointer-backed array borrow can escape unflagged

**File:** `hir_checks/ownership/borrow_escape.rs:132-144`.

```rust
fn is_escapable_ref(ty: &HirType) -> bool {
    match ty {
        HirType::HeapOwned(_) | HirType::HeapShared(_) | HirType::HeapWeak(_)
        | HirType::Borrow(_) | HirType::ArenaRef(_, _) | HirType::User(_) => true,
        HirType::Nullable(inner) => is_escapable_ref(inner),
        _ => false,
    }
}
```

The `HirType` enum (`axle_hir/src/ty/mod.rs:66-173`) also has
`Array { elem, size }`, `Function(FunctionSig)`, `Task`, `Future`,
`Tuple`, `Ptr`, `Vec`, `Range`. `Ptr` is intentionally excluded (unsafe-
gated, E0707, documented). `Vec`/`Range`/`Tuple`/primitives are by-value
copies — correctly excluded. But a **dynamic `Array`** (`ArraySize::Dynamic`)
is pointer/fat-pointer-backed: a `borrowed [T]` returned or stored could
dangle exactly like a `User`/`Borrow` reference. It currently returns
`false` → the param is never entered into `borrow_params` → no E0513.

```axle
fn f(arr : [i32]) : [i32] { arr }   // borrowed dynamic array returned → MISS (à confirmer)
```

Whether this is exploitable depends on how a `borrowed` array parameter
is *typed* in the HIR — if it lowers to `HirType::Array{..}` (value-typed,
ownership `Borrowed`) rather than `Borrow(Array)`/`Ptr`, the gap is real.
*(à confirmer — inspect the param type a `borrowed [T]` lowers to.)*
`Function`/`Task`/`Future` borrows are a narrower, more theoretical
concern.

**Severity:** S2 — potential under-report (dangling array reference); the
check errs toward under-reporting by design (`borrow_escape.rs:64-71`),
but a whole *type family* slipping through is worth closing or explicitly
documenting as out-of-scope.

**FIX:** if `borrowed [T]` is reference-backed, add
`HirType::Array { .. } => true` (gated on dynamic size if fixed arrays
are by-value), and document the deliberate exclusions
(`Function`/`Task`/`Future`) in the module doc the way `Ptr` is already
justified.

---

### S2-2 — `apply_lvalue_write` unconditionally restores a `Param` to `LiveOwned`, erasing its `LiveBorrow` contract

**File:** `hir_checks/ownership/flow/diagnostics.rs:93-106`.

```rust
HirLValue::Param(id) => {
    state.set(BindingKey::Param(id.0), BindingState::LiveOwned);
}
```

`seed_params` (`state.rs:138-146`) seeds a `borrowed`/`mut` parameter as
`LiveBorrow` precisely so that an `own`-transfer out of it trips E0504
(`own_from_borrow`, `diagnostics.rs:70-73`). But any write to that param
(`p = …`, `p += …`, `p++`) flips it to `LiveOwned`. After that, an
`own`-transfer of `p` is accepted as a legitimate move — the
"transferred from a binding the caller only borrowed" guarantee is lost.

```axle
fn f(mut p : Box) {
    p = something          // LiveBorrow → LiveOwned
    consume(own p)         // should still be E0504 (caller owns p); now accepted
}
```

`mutate.rs` independently requires a `mut` param to be written, so this
overlaps the common case, but the *ownership* contract (you may mutate
through the borrow, you may not move it out) is silently relaxed.

**Severity:** S2 — logic hole that relaxes a borrow→own escape check; not
as acute as the S1 pair but it weakens E0504 in a reachable shape.

**FIX:** when re-binding a `Param`, preserve the *borrow-ness* of the
original parameter (restore to `LiveBorrow` if the param's
`OwnershipKind` was `Borrowed`/`Mutable`, else `LiveOwned`). That needs
the param-ownership map threaded into `apply_lvalue_write` (it already
lives in `seed_params`' input) — or, simpler, never downgrade a
`LiveBorrow` param on write (a write to a borrow does not transfer
ownership).

---

### S3-1 — The branch "clone-and-meet" and "collect-locals-then-forget" patterns are duplicated 6+ times

**Files:** `flow/walk/expr.rs:140-148` (Ternary), `:183-203` (Match),
`:204-220` (MatchType), `:254-263` (NullCoalesce);
`flow/walk/stmt.rs:40-57` (If), `:123-149` (TryCatch), `:150-161`
(TryResources), `:162-170` (Synchronized); `flow/walk/branches.rs:58-78`
(loop fixpoint).

The same idiom — `let mut s = state.clone(); walk(...); collect_block_locals(...);
s.forget_local_keys(...); merged = merged.meet(&s)` — is open-coded at
every join. `Match` and `MatchType` are almost byte-identical (only the
guard walk differs). `If`, `TryCatch`, `TryResources`, `Synchronized`,
and the loop fixpoint each re-spell `collect_block_locals(block, &mut v);
state.forget_local_keys(&v)`.

**Severity:** S3 — debt; every copy is a place the join semantics can
drift out of sync (and S3-2 below shows it already has).

**FIX:** extract two helpers in `flow/walk/` (or `state.rs`):
`fn walk_branch_block(t, block, entry: &State) -> State` (clone, walk,
forget that block's locals, return the post-state) and
`fn meet_all(branches: impl Iterator<Item = State>) -> Option<State>`.
The arm-loops in `Match`/`MatchType` collapse to one shared call.

---

### S3-2 — Per-arm local-forget is applied for `If`/`TryCatch` but NOT for `Match`/`MatchType`/`Ternary`/`NullCoalesce`

**Files:** present in `flow/walk/stmt.rs:44-52` (If forgets `then`/`else`
block locals); **absent** in `flow/walk/expr.rs:183-203` (Match),
`:204-220` (MatchType), `:140-148` (Ternary), `:254-263` (NullCoalesce).

The `If` arm carefully forgets each branch's block-locals before the
`meet` so the join never carries entries for out-of-scope locals; the
expression-level branch joins do not. This is *currently sound* only
because of the per-function-unique-`LocalId` invariant (a dead arm-local
id is never re-read), so a leaked `Consumed`/`Dropped` entry is inert —
**but** it is an inconsistency that the unique-id invariant alone keeps
safe, and it diverges from the documented "locals declared inside a
branch are forgotten before `meet`" rule (`flow-lattice.md:54-56`).

**Severity:** S3 — consistency / latent-soundness; folding into the S3-1
helper fixes it for free.

**FIX:** route every branch join through the `walk_branch_block` helper
from S3-1 so arm-body locals are forgotten uniformly. (Match/Ternary arm
bodies that are value-`Block`s declare locals; those should be forgotten
like If's.)

---

### S3-3 — E0281 counts only lvalue writes, missing mutation via a mutating method call — diverges from the spec

**File:** `hir_checks/ownership/mutate.rs:35-46`; spec
`.claude/docs/sema/checks/ownership.md:22`.

`MutationTracker::visit_expr` records a mutation only when
`expr.lvalue_write_target()` is `Some` (`Assign`/`Compound`/`IncDec`,
`predicates.rs:25-35`). The ownership doc states a `mut` param is
considered mutated by "`x.field = ...`, `x.method_that_mutates()`". A
`mut` param mutated **solely** through a mutating method call
(`p.push(v)`) has no lvalue-write with root `p`, so E0281 fires falsely
("`p` is `mut` but never mutated").

```axle
fn f(mut p : List<i32>) { p.add(1); }   // mutated via method → false E0281 (à confirmer)
```

Either the analysis under-counts (false positive E0281) or the doc
overstates the rule. `keywords.md:36-37` only shows the field-write form,
so the two docs already disagree. *(à confirmer — does Axle model a
"mutating method" as an lvalue write, or is method-only mutation simply
not counted?)*

**Severity:** S3 — false-positive diagnostic risk + doc/impl drift
(CONV-035). Not a memory-safety issue (E0281 is a lint), hence S3 not S2.

**FIX:** decide the intended semantics. If method-mutation counts, also
record a mutation when a `mut` param is the receiver of a call whose
callee mutates `self` (needs callee introspection, like
`apply_call_consume`). Otherwise correct `ownership.md:22` to drop
`x.method_that_mutates()`.

---

### S3-4 — `MAX_LOOP_ITERS = 8` is a local `const` (shared-threshold candidate)

**File:** `flow/walk/branches.rs:49`.

The fixpoint cap is a bare local `const`. It is not currently shared with
codegen, so CONV-007 (`axle_common::limits`) does not strictly bite — but
it is a tuning knob with a justification comment, and the project's SSOT
convention favours hoisting such limits. Low confidence this is a
violation; flagged for consistency.

**Severity:** S3 (borderline S4) — debt.

**FIX:** if any other pass references a fixpoint bound, move it to
`axle_common::limits::OWNERSHIP_FIXPOINT_MAX_ITERS`; otherwise leave it
with the existing comment.

---

### S3-5 — Flow is not truncated at `return` / `throw`; statements after a diverging stmt are walked as reachable

**Files:** `flow/walk/stmt.rs:32` (`Return`), `:122` (`Throw`).

`walk_stmt` walks `Return`/`Throw` operands but does not mark the rest of
the block unreachable; subsequent statements continue to mutate the
lattice. The `Throw` arm already documents this (`stmt.rs:104-108`). The
practical effect is possible *spurious* diagnostics on dead code after a
`return` (e.g. a `consume` in unreachable code flagged), not a missed
escape — so it errs toward over-reporting, the safe side. E0507 (free in
unreachable branch) is explicitly deferred (`flow/mod.rs:31-33`).

**Severity:** S3 — precision debt, acknowledged in-code.

**FIX:** track a `diverged` flag in the block walk and skip lattice
mutation (still walk for nested-block local collection) after a `Return`
/ unconditional `Throw`. Low priority — pairs with the queued E0507 work.

---

### S4-1 — `Span::dummy()` in a non-test helper (CONV-024 boundary)

**File:** `hir_builder/util/root_binding.rs:70` — `Span::dummy()` inside
the `#[cfg(test)]` module (`node` helper). This is *inside* the test
module, so CONV-024 is **not** violated. Flagged only to confirm it was
checked: the `Span::dummy()` is test-only and legitimate. No action.

**Severity:** S4 — informational (verified clean).

### S4-2 — Magic env-var string `"AXLE_DEBUG_OWNERSHIP_FIXPOINT"`

**File:** `flow/walk/branches.rs:84-87`. The debug-toggle env var is a
bare string literal at the use site. Minor; if other debug toggles exist
they could share a small `debug_env` module. Cosmetic.

**Severity:** S4 — idiom.

---

## Doublons

1. **Clone-and-meet branch join** — 6 copies (see S3-1): `expr.rs`
   Ternary/Match/MatchType/NullCoalesce, `stmt.rs` If/TryCatch. Extract
   `walk_branch_block(t, block, entry) -> State` + `meet_all(iter)`.
2. **`collect_block_locals(..) ; forget_local_keys(..)`** — 7 copies:
   `stmt.rs:44-52` (If ×2 arms), `:127-129`/`:134-136`/`:144-146`
   (TryCatch try/catch/finally), `:158-160` (TryResources), `:167-169`
   (Synchronized), `branches.rs:58-70` (loop). Fold into the helper above.
3. **`Match` vs `MatchType` arm loops** (`expr.rs:183-203` vs `:204-220`)
   — identical except the guard walk; one parametrised helper covers both.
4. **`rmw_target_key` (`expr.rs:16-25`) vs `key_of` (`diagnostics.rs:112-120`)
   vs `escape_via`/`root_binding_of_lvalue` lvalue classification** — three
   slightly different `HirLValue → key/Option` projections live side by
   side. Not identical (different return types, different "Field/Index/Deref
   → None vs root" policy), so not a strict dup, but they should share a
   documented taxonomy so a new `HirLValue` variant is handled
   consistently across all three. Low priority.

## Fichiers trop longs / découpage

The prompt flagged `borrow_escape.rs` (498), `flow/walk/expr.rs` (387),
and `flow/mod.rs` (356) as split candidates. **CONV-017 caps *production*
lines at 450, excluding inline `#[cfg(test)]` modules** (the watchdog
`tools/check_file_lengths.sh` uses `tools/lib/test_boundary.sh`). Measured
against that rule:

| File | Total | Test mod starts | Production ≈ | CONV-017 |
|---|---|---|---|---|
| `borrow_escape.rs` | 498 | line 284 | **283** | OK |
| `flow/walk/expr.rs` | 387 | line 268 | **267** | OK |
| `flow/mod.rs` | 356 | line 94 | **93** | OK |
| `flow/walk/stmt.rs` | 204 | — (none) | 204 | OK |
| `flow/state.rs` | 166 | line 150 helper only | ~165 | OK |
| `flow/diagnostics.rs` | 162 | — | 162 | OK |
| `mutate.rs` | 155 | line 48 | 47 | OK |
| `flow/walk/branches.rs` | 135 | — | 135 | OK |
| `ownership/mod.rs` | 96 | line 33 | 31 | OK |
| `flow/tracker.rs` | 76 | — | 76 | OK |
| `flow/walk/mod.rs` | 55 | — | 55 | OK |

**No file violates CONV-017.** The high raw counts are large, valuable
test modules (`borrow_escape.rs` carries 214 lines of E0513 tests;
`flow/mod.rs` 263 lines of fixpoint/refcount tests). **No split is
required** — splitting production that is already focused (one
responsibility per file, folders by language taxonomy per CONV-018) would
add wiring `mod.rs` churn for no readability gain. If anything,
`borrow_escape.rs`'s 71-line module doc (lines 1-71) is the only
arguable candidate to trim, but it is high-value soundness prose, not
dead weight. **Recommendation: leave file boundaries as-is.**

## Centralisation/SSOT

- **Diagnostics:** all messages route through `SemanticError::*` named
  factories (`borrow_escapes_owner`, `use_after_consume`, `use_after_free`,
  `conditional_consume`, `own_from_borrow`, `refcount_imbalance`,
  `mut_param_never_mutated`) — CONV-008 respected, no inline `format!` at
  diagnostic sites.
- **Names:** id→name fallbacks go through `axle_hir::naming::fallback_*`
  and `SELF_PARAM_NAME` (no hard-coded `"self"`) — good.
- **Thresholds:** `MAX_LOOP_ITERS` is the one local numeric constant
  (S3-4) — not shared, low impact.
- **Magic string:** the `AXLE_DEBUG_OWNERSHIP_FIXPOINT` env var (S4-2).
- No inline ABI symbols, no LLVM labels, no `TypeId::new(0)`, no
  `{:?}`-on-type in a diagnostic in scope — clean.

## Synthèse priorisée

| # | Sév | Fichier:ligne | Problème | Fix |
|---|---|---|---|---|
| S1-1 | S1 | `borrow_escape.rs:189-195` | borrow returned via value-`Block` tail → no E0513 (dangling) | recurse into `block.result` as a return position; doc is wrong |
| S1-2 | S1 | `flow/state.rs:80-132` | `meet(Consumed{s1},Consumed{s2})` → debug panic / release resurrects as `LiveBorrow` (missed double-move) | add a non-readable equal-kind merge arm; compare on kind, keep earliest span |
| S2-2 | S2 | `flow/diagnostics.rs:93-106` | write to a `borrowed`/`mut` param → `LiveOwned`, erasing E0504 contract | preserve borrow-ness on param re-bind |
| S2-1 | S2 | `borrow_escape.rs:132-144` | `is_escapable_ref` omits dynamic `Array` (à confirmer) | add `Array` if reference-backed; document the rest |
| S3-1 | S3 | `expr.rs`/`stmt.rs`/`branches.rs` | clone-and-meet + collect/forget duplicated 6-7× | extract `walk_branch_block` + `meet_all` |
| S3-2 | S3 | `expr.rs:183-263` | Match/Ternary/NullCoalesce don't forget arm locals (If does) | route through the S3-1 helper |
| S3-3 | S3 | `mutate.rs:35-46` | E0281 misses method-call mutation; doc drift | reconcile impl ↔ `ownership.md:22` |
| S3-4 | S3 | `branches.rs:49` | `MAX_LOOP_ITERS` local const | hoist if shared, else keep |
| S3-5 | S3 | `stmt.rs:32,122` | flow not truncated at `return`/`throw` (over-reports dead code) | track `diverged` flag |
| S4-2 | S4 | `branches.rs:84-87` | magic env-var string | minor |

**Recommended order:** S1-2 first (it panics the compiler on a common
pattern and is a localized lattice fix), then S1-1 (the dangling-borrow
hole), then S2-2/S2-1, then the S3 refactor (S3-1 subsumes S3-2). Each S1
fix must land with a `compile_fail` / invariant test per CONV-034 so the
hole stays closed.
