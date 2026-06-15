# Plan — Close out the 18 May bug audit + actionable coverage gaps

## Context

> ⚠️ **Update 2026-06-15.** The source audit `.claude/audit/sprint-02/AUDIT_BUGS_18_05_2026.md`
> **no longer exists** (the `sprint-02/` directory has been emptied), and
> `.claude/roadmap/remaining.md` carries no `BUG-008`/`BUG-015` reference. So **Part A2
> below is moot** — there is no audit file to annotate and nothing to move in the roadmap.
> The two headline bugs remain verified-fixed in code (below). The still-actionable work is
> **A1** (regression sample) and **B1/B2/B3** (the three coverage-gap fixes) — all confirmed
> still pending.

`.claude/audit/sprint-02/AUDIT_BUGS_18_05_2026.md` (now deleted) reported 2 bugs and 8
coverage gaps. A line-by-line re-verification of the current code shows **both
headline bugs are already fixed**:

- **BUG-008** (field-write on a by-value temporary, silent no-op): now rejected
  in sema with **E0001 `cannot_mutate_temporary_field`**
  (`crates/axle_sema/src/hir_builder/expr/access_grp/lvalue.rs:57-59`, gated on
  `has_addressable_root`, `:134-146`). Writes through genuine by-value locals
  correctly persist (value-type semantics) and are covered by
  `tests/samples/compile_pass/structs/struct_field_write.axle`. **Gap: no
  `compile_fail` sample locks the rejection of the temporary case.**
- **BUG-015** (fptosi UB on out-of-range / NaN / ±Inf): fully resolved. Codegen
  uses the saturating `@llvm.fptosi.sat.iN.fM` intrinsic
  (`crates/axle_codegen/src/hir_codegen/expr/casts.rs:118-154`) and surface `as`
  float→int is rejected in sema with E0001 `float_to_int_cast_forbidden`
  (`crates/axle_sema/src/hir_builder/expr/coerce/type_ops.rs:66-79`), already
  covered by `compile_fail/types/float_as_int_forbidden.axle` and siblings.

Of the 8 §3 coverage gaps: **#8 is already resolved** (write-path bounds checks
are now policy-driven via `BoundsCheckPolicy`); **#3/#4/#5 are
intentional/documented-by-design** (single-module arena invariant, TLS arena
fast-path, coarse `double_await`). The actionable, low-risk gaps are **#1, #6,
#7**.

Outcome of this work: the audit's findings are formally closed (regression test
+ timeless doc update), and three real diagnostic/hardening gaps are tightened.

---

## Part A — Close the audit loop

### A1. Add the missing BUG-008 regression test
Create `tests/samples/compile_fail/structs/field_write_temporary_rejected.axle`
mirroring the existing `compile_fail` header convention (`// EXPECT_ERROR: E0001`
+ a one-line rationale). Body reproduces the audit scenario:

```axle
// EXPECT_ERROR: E0001
// Writing a field of a temporary (a by-value call result with no
// backing storage) is rejected — the write would spill into a
// throwaway alloca and be silently discarded. See
// lvalue.rs `cannot_mutate_temporary_field`.
struct P { x : i32, y : i32 }
fn get_p() : P { return P { x: 1, y: 2 }; }
fn main() : i32 {
    get_p().x = 42;   // must be rejected, not a silent no-op
    return 0;
}
```

The sema sample harness (`crates/axle_sema/tests/samples.rs`) asserts purely on
directory placement (`compile_fail/` ⇒ ≥1 diagnostic), so dropping the file in
is sufficient; the `EXPECT_ERROR` comment is documentary.

### ~~A2. Mark the audit + roadmap as resolved~~ — **MOOT (no targets exist)**
The audit file `.claude/audit/sprint-02/AUDIT_BUGS_18_05_2026.md` has been deleted
and `.claude/roadmap/remaining.md` carries no `BUG-008`/`BUG-015` reference, so there
is nothing to annotate or move. Skip this step. (Only A1 remains for Part A.)

---

## Part B — Actionable coverage gaps (#7, #6, #1)

### B1. Gap #7 — `unsupported_features` reports all nested unsupported shapes
**File:** `crates/axle_sema/src/hir_checks/unsupported_features.rs:48-51`
**Problem:** the `TryResources(_)` arm pushes its E0703 and returns without
recursing, so a lambda/async-block/nested-TryResources inside the body (or a
resource initializer) is only reported on a second compile pass.
**Fix:** after `self.errors.push(SemanticError::try_resources_not_implemented(stmt.span))`,
also call `walk_hir_stmt(self, stmt)`. The generic walk already descends into
`tr.resources` + `tr.body` (`crates/axle_hir/src/visitor/visit.rs:170-175`), so
nested E0700/E0701/E0703 surface in the same pass. `walk_hir_stmt` is already
imported in this file.
**Note:** confirm no duplicate-error path (the outer TryResources error fires
once from the arm; the body walk only adds *inner* diagnostics). Add/extend a
unit test in the module's `#[cfg(test)]` block asserting a lambda nested in a
TryResources body yields **both** E0703 and E0700.

### B2. Gap #6 — peel `Nullable` in the for-of range-shape check
**File:** `crates/axle_sema/src/hir_checks/range_check.rs:56-63`
(`check_for_of_iterable`).
**Problem:** `matches!(&iter.ty, HirType::Range(_))` rejects a
`Nullable<Range<T>>`-typed iterable outright, inconsistent with how other checks
peel `Nullable`.
**Fix:** peel any `HirType::Nullable(inner)` wrapper(s) before the `Range`
shape test, so a range-typed binding that happens to carry a nullable wrapper is
not spuriously flagged as "not a Range".
**Confidence / safety caveat (lowest-priority item):** this only relaxes the
*type-shape* diagnostic. Implementation MUST verify that iterating a
possibly-null range cannot reach codegen unproven — Axle already requires
null-narrowing proof for nullable access elsewhere. If for-of over a nullable
range is *not* independently null-checked, do **not** peel (it would open a
null-deref); instead leave the reject in place. Decide this during
implementation by checking how nullable iterables are handled downstream; the
test below pins whichever behavior we land on.
**Test:** extend the module's `#[cfg(test)]` (mirroring
`for_of_range_iterable_is_silent` at `:126-136`) with a `Nullable(Range(I32))`
iterable asserting the chosen behavior.

### B3. Gap #1 — debug-only self-consistency guard in `array_storage`
**File:** `crates/axle_codegen/src/hir_codegen/array_storage.rs:43-45` and
`:74-76` (the non-`Bool` early-return pass-throughs in `narrow_to_hir` /
`widen_to_storage`).
**Problem:** both helpers special-case only `Bool` (stored `i8`, used `i1`) and
pass every other type through untouched, on the unstated assumption that storage
type == natural HIR mapping. `Char` is stored as `i32`
(`crates/axle_codegen/src/hir_codegen/types.rs`), so the assumption holds today,
but a future narrowing (e.g. Char→i16) would silently corrupt array element
reads/writes with no diagnostic.
**Fix:** in the non-`Bool` branch, add a `debug_assert!` that the array element
**storage** type equals the natural HIR mapping for that type — i.e.
`HirTypeMapper::array_elem_storage_type(target)` agrees with
`HirTypeMapper::map(target)`. Debug-only, so it adds nothing to release builds;
it converts the latent silent-corruption risk into a loud test/CI failure the
moment a new wide-storage type is introduced without updating these helpers.
Comment states the invariant in timeless WHY form (CONV-029).

---

## Critical files

| Change | File |
|---|---|
| A1 new sample | `tests/samples/compile_fail/structs/field_write_temporary_rejected.axle` |
| A2 doc | `.claude/audit/sprint-02/AUDIT_BUGS_18_05_2026.md`, `.claude/roadmap/remaining.md` |
| B1 (#7) | `crates/axle_sema/src/hir_checks/unsupported_features.rs` |
| B2 (#6) | `crates/axle_sema/src/hir_checks/range_check.rs` |
| B3 (#1) | `crates/axle_codegen/src/hir_codegen/array_storage.rs` |

All edits are small and surgical; no new modules, no public-API or layer
changes. Each touched file stays well under the 450-line cap (CONV-017).

---

## Verification

```bash
# Targeted unit tests for the sema gaps
cargo test -p axle_sema unsupported_features
cargo test -p axle_sema range_check

# Sample harness picks up the new compile_fail file (directory-driven)
cargo test -p axle_sema --test samples

# Cross-pass invariants must stay green
cargo test -p axle_sema --test invariants

# Full gate
cargo build --workspace \
  && cargo test --workspace \
  && cargo clippy --workspace -- -D warnings \
  && cargo fmt --check

# Convention watchdogs (B3 touches codegen; B1/B2 touch sema)
bash tools/check_no_panic_family.sh
bash tools/check_no_temporal_marker.sh
bash tools/check_file_lengths.sh
```

Expected: the new sample fails-as-expected (E0001), the two sema unit tests pass,
all invariants and watchdogs stay green.

---

## Out of scope (deferred — rationale)

- **§3 #2** (ownership `walk_loop_body_fixpoint` 8-iter cap, silent widen in
  release): a real design decision (promote to a diagnostic vs keep coarse) —
  the user excluded the "everything actionable" option that covered it.
- **§3 #3 / #4** (single-module arena invariant; TLS fast-path non-atomic load):
  sound under today's single-module-per-binary + thread-local execution model;
  only relevant if a multi-TU link mode or arena-crossing spawn is introduced.
- **§3 #5** (`double_await` not branch-aware): intentionally coarse and
  documented; full lattice tracking is a separate effort.
- **§3 #8**: already resolved via `BoundsCheckPolicy`.
