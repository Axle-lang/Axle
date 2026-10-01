# Plan — Three coverage gaps: nested unsupported features, nullable ranges, array-storage width

> **VIABLE** — all three sites still carry the shape described below, and each
> fix is local: one `walk_hir_stmt` call, one `peel_nullable`, one
> `debug_assert!`.

## Context

Three diagnostic / hardening gaps, each low-risk and independently landable.
None is a live miscompile today; each is a silent-failure channel that only
opens when something else changes — a second compile pass hiding a nested
error, a nullable-wrapped range reaching the shape check, a new wide-storage
element type.

---

## B1. `unsupported_features` reports all nested unsupported shapes

**File:** `crates/2-sema/axle_sema/src/hir_checks/unsupported_features.rs:50-53`

**Problem:** the `TryResources(_)` arm pushes its E0703 and falls out of the
match without recursing (the `_ => walk_hir_stmt(self, stmt)` arm at `:71` is
the only descent), so a lambda / async-block / nested `TryResources` inside the
body — or inside a resource initializer — is only reported on a second compile
pass.

**Fix:** after `self.errors.push(SemanticError::try_resources_not_implemented(stmt.span))`,
also call `walk_hir_stmt(self, stmt)`. The generic walk already descends into
`tr.resources` + `tr.body` (`crates/0-base/axle_hir/src/visitor/visit.rs`,
`HirStmtKind::TryResources(tr)` arm), so nested E0700 / E0701 / E0703 surface in
the same pass. `walk_hir_stmt` is already imported in this file (`:28`).

**Note:** confirm no duplicate-error path — the outer `TryResources` error fires
once from the arm; the body walk only adds *inner* diagnostics. Extend the
module's `#[cfg(test)]` block (beside
`test_unsupported_try_resources_reports_e0703`) with a lambda nested in a
`TryResources` body, asserting **both** E0703 and E0700.

---

## B2. Peel `Nullable` in the for-of range-shape check

**File:** `crates/2-sema/axle_sema/src/hir_checks/flow/range_check.rs:59-73`
(`check_for_of_iterable`).

**Problem:** the match on `&iter.ty` tests `HirType::Range(_)` directly, so a
`Nullable<Range<T>>`-typed iterable is rejected outright with
`for_of_non_range_iterable` — inconsistent with how other checks peel
`Nullable`.

**Fix:** peel any `HirType::Nullable` wrapper before the `Range` shape test.
`HirType::peel_nullable()` (`crates/0-base/axle_hir/src/ty/peel.rs`) is the SSOT
helper; no local unwrapping.

**Confidence / safety caveat — lowest-priority item.** This only relaxes the
*type-shape* diagnostic. Implementation MUST verify that iterating a
possibly-null range cannot reach codegen unproven — Axle already requires
null-narrowing proof for nullable access elsewhere. If for-of over a nullable
range is *not* independently null-checked, do **not** peel (it would open a
null-deref); leave the reject in place. Decide during implementation by checking
how nullable iterables are handled downstream; the test below pins whichever
behavior lands.

**Test:** extend the module's `#[cfg(test)]` mirroring
`for_of_range_iterable_is_silent` (`:202`) with a `Nullable(Range(I32))`
iterable asserting the chosen behavior.

---

## B3. Debug-only self-consistency guard in `array_storage`

**File:** `crates/3-codegen/axle_codegen/src/hir_codegen/array_storage.rs:44-45`
and `:71-72` — the non-`Bool` early returns in `narrow_to_hir` /
`widen_to_storage`.

**Problem:** both helpers special-case only `Bool` (stored `i8`, used `i1`) and
pass every other type through untouched, on the unstated assumption that the
element **storage** type equals the natural HIR mapping. `Char` is stored as
`i32` (`hir_codegen/types.rs`), so the assumption holds; a future narrowing
(e.g. `Char` → `i16`) would silently corrupt array element reads and writes with
no diagnostic.

**Fix:** in the non-`Bool` branch, add a `debug_assert!` that
`HirTypeMapper::array_elem_storage_type(target)` agrees with
`HirTypeMapper::map(target)`. Debug-only, so it adds nothing to release builds;
it converts a latent silent-corruption risk into a loud test / CI failure the
moment a new wide-storage type is introduced without updating these helpers.
The comment states the invariant in timeless WHY form (CONV-029).

---

## Critical files

| Change | File |
|---|---|
| B1 | `crates/2-sema/axle_sema/src/hir_checks/unsupported_features.rs` |
| B2 | `crates/2-sema/axle_sema/src/hir_checks/flow/range_check.rs` |
| B3 | `crates/3-codegen/axle_codegen/src/hir_codegen/array_storage.rs` |

All edits are small and surgical; no new modules, no public-API or layer
changes. Each touched file stays well under the 450-line cap (CONV-017).

---

## Verification

```bash
cargo test -p axle_sema unsupported_features
cargo test -p axle_sema range_check
cargo test -p axle_sema --test samples
cargo test -p axle_sema --test invariants

cargo build --workspace \
  && cargo test --workspace \
  && cargo clippy --workspace -- -D warnings \
  && cargo fmt --check

bash tools/watchdogs/check_no_panic_family.sh
cargo run -p axle_internal_lint -- --rule temporal-marker
cargo run -p axle_internal_lint -- --rule file-too-long
```

Each new test must be shown red without its fix — a guard that passes on the
unfixed code certifies it.

---

## Out of scope (deferred — rationale)

- **Ownership `walk_loop_body_fixpoint` 8-iteration cap** (silent widen in
  release): a real design decision — promote to a diagnostic vs keep coarse.
- **Single-module arena invariant; TLS arena fast-path non-atomic load**: sound
  under today's single-module-per-binary + thread-local execution model; only
  relevant if a multi-TU link mode or an arena-crossing spawn is introduced.
- **`double_await` not branch-aware**: intentionally coarse and documented; full
  lattice tracking is a separate effort.
