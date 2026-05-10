# 13 — ERROR MESSAGES & DEVELOPER UX

> **Audience**: Claude Code agents adding new diagnostics or auditing the catalog.
> **Source of truth**:
> - Sema codes (current, in-flight): `crates/axle_sema/src/error/code.rs`
> - Renumbered codes (rearchitecture target): `crates/axle_diagnostics/src/code.rs`
> - Message factories: `crates/axle_sema/src/error/msg/*.rs`
> - Rendering: `ariadne` 0.4 via `crates/axle_diagnostics/src/diagnostic.rs`

This document lists what the catalog actually contains, where each code is minted, and what slots are reserved or retired. Do **not** add a code to this document until the variant exists in `code.rs` and at least one factory mints it.

---

## 1. Philosophy

Five non-negotiable rules:

1. **No raw technical jargon.** Never "expected `Token::Semicolon`". Always "expected `;` after this statement".
2. **Always a hint.** Every diagnostic ships with a `help:` line proposing a fix or a direction.
3. **Show the source.** The offending span is highlighted with `ariadne`.
4. **One message, one problem.** Compound diagnostics are split into multiple emissions.
5. **Human language.** Imperative mood, full sentences in `help:` text.

---

## 2. Wire format

Rendered output (ariadne):

```
error[E0501]: own<T> consumed twice along this path
  ┌─ src/main.axle:14:9
  │
14│         release(buf)
  │         ^^^^^^^^^^^^ second consume on this branch
  │
  = help: clone the value before the first consume, or restructure the
          control flow so only one branch consumes.
```

Severities live in `axle_diagnostics::Severity`:

```rust
pub enum Severity {
    Error,    // blocks compilation
    Warning,  // compiles, suspect
    Info,     // suggestion
}
```

---

## 3. Catalog

### 3.1 Migration in progress — two numbering schemes coexist

The renumbering audit (wave 6, see `axle_diagnostics::ErrorCode::legacy_name`) re-bins the codes by family: 1xx types, 2xx declarations, 3xx flow, 4xx exceptions, 5xx ownership, W0xxx warnings. During the migration, sema still mints legacy codes (`E0001`–`E0282`) and the diagnostic crate translates them on the way out. The legacy code is what users see today; the renumbered code is what `axle_diagnostics::ErrorCode::as_str` returns going forward.

Below: the **legacy / current** view (what is actually emitted today). The renumbered mapping is in the source files cited above — update there, not here.

### 3.2 Type & shape errors

| Code  | Status     | Trigger                                                     |
|-------|------------|-------------------------------------------------------------|
| E0001 | IMPLEMENTED| Type / shape mismatch. Used as a catch-all by 25+ named factories in `error::msg::*`. Splitting into sub-codes deferred (user-observable). |
| E0002 | IMPLEMENTED| Undefined variable.                                         |
| E0003 | IMPLEMENTED| Duplicate declaration.                                      |
| E0004 | IMPLEMENTED| Cannot assign to immutable / access violation.              |
| E0006 | IMPLEMENTED| Wrong number of arguments.                                  |
| E0009 | IMPLEMENTED| Return type mismatch.                                       |
| E0014 | IMPLEMENTED| Undefined type.                                             |
| E0015 | IMPLEMENTED| Method not found on type.                                   |
| E0016 | IMPLEMENTED| Field not found on type.                                    |
| E0017 | IMPLEMENTED| Undefined namespace.                                        |
| E0018 | IMPLEMENTED| Callee expression is not callable.                          |

### 3.3 Control flow

| Code  | Status     | Trigger                                                     |
|-------|------------|-------------------------------------------------------------|
| E0008 | IMPLEMENTED| `break` outside loop.                                       |
| E0013 | IMPLEMENTED| `continue` outside loop.                                    |
| E0021 | IMPLEMENTED| Unreachable code after a terminator.                        |

### 3.4 Exceptions

| Code  | Status     | Trigger                                                     |
|-------|------------|-------------------------------------------------------------|
| E0005 | IMPLEMENTED| Unhandled (checked) exception.                              |

### 3.5 Arithmetic & SIMD

| Code  | Status     | Trigger                                                     |
|-------|------------|-------------------------------------------------------------|
| E0019 | IMPLEMENTED| Division by zero (literal RHS).                             |
| E0290 | IMPLEMENTED| SIMD vector type used outside a numeric context.            |

### 3.6 Bounds checking

| Code  | Status     | Trigger                                                     |
|-------|------------|-------------------------------------------------------------|
| E0293 | IMPLEMENTED| Index proven out of bounds (literal or static-range overflow). |
| E0294 | IMPLEMENTED| Index proven negative.                                      |
| E0295 | IMPLEMENTED| Index not statically provable; user must add an `if` guard. |

### 3.7 Ownership — declaration-level

| Code  | Status     | Trigger                                                     |
|-------|------------|-------------------------------------------------------------|
| E0281 | IMPLEMENTED| `mut<T>` parameter declared but never mutated.              |
| E0282 | IMPLEMENTED| Refcount operation on non-refcounted type.                  |

### 3.8 Ownership — flow-sensitive (the lattice)

| Code  | Status     | Trigger                                                     |
|-------|------------|-------------------------------------------------------------|
| E0501 | IMPLEMENTED| `own<T>` consumed multiple times along a control-flow path. Refines retired E0280 with branch-awareness. |
| E0504 | IMPLEMENTED| `own<T>` argument transferred from a binding the caller only borrowed. |
| E0505 | IMPLEMENTED| Conditional consume — one branch consumed, another did not, a later read merges into `MaybeConsumed`. |
| E0506 | IMPLEMENTED| Use after free.                                             |
| E0508 | IMPLEMENTED| Refcount imbalance — `__retain(x)` ≠ `__release(x)` on a binding. |

### 3.9 Concurrency

| Code  | Status     | Trigger                                                     |
|-------|------------|-------------------------------------------------------------|
| E0509 | IMPLEMENTED| `spawn fn(&local, …)` — argument captures caller-local; thread can outlive the stack frame. |
| E0510 | IMPLEMENTED| Double-await on the same future handle.                     |

### 3.10 Unsupported-yet (parsed, walked, refused)

These exist so the diagnostic surfaces a span and a reason instead of a codegen-stage panic. Each ships with a hint pointing at the audit ledger entry that tracks its implementation.

| Code  | Status     | Trigger                                                     |
|-------|------------|-------------------------------------------------------------|
| E0700 | SPEC ONLY  | Lambda / closure not yet implemented.                       |
| E0701 | SPEC ONLY  | `async { … }` block at expression position not yet implemented. |
| E0703 | SPEC ONLY  | `try (resource) { … }` (try-with-resources) not yet implemented. |
| E0704 | SPEC ONLY  | `unset(x)` statement not yet implemented.                   |
| E0705 | SPEC ONLY  | Nested type declaration inside a function body.             |

### 3.11 Retired or reserved slots

Tracked verbatim from `crates/axle_sema/src/error/code.rs` so anyone editing the catalog has a single place to check before reusing a number:

- **E0007, E0010, E0011, E0012** — retired. Were minted only by constructor helpers no pass called. Slots reusable without renumbering existing codes.
- **E0020** — never minted. Gap kept for symmetry with the pre-`E0021` unreachable diagnostic.
- **E0280** — retired. The counter-based `own<T>` consume check was replaced by the branch-aware `E0501`. Kept in the legacy-name map so historical diagnostics still resolve.
- **E0502, E0503, E0507** — reserved for flow-sensitive ownership rules not yet landed (lattice expansion gated on the loop-fixpoint refinement).
- **E0517** — referenced in `04-SEMA.md` historically but never introduced. Slot is free.

### 3.12 Warnings (`Wxxxx`)

The renumbered crate (`axle_diagnostics`) defines `W0101` (unreachable code), `W0102` (unused variable), `W0103` (dead function). Sema does not yet route warnings through the `W` namespace consistently — most still use `Severity::Warning` on an `Exxxx` code. Fixing this is part of the migration cited in §3.1.

---

## 4. Implementation guide

### 4.1 Adding a new code

1. Add the variant to `crates/axle_sema/src/error/code.rs` *and* (if user-facing) `crates/axle_diagnostics/src/code.rs`. Document the trigger in the `///` comment — this doc is regenerated from those.
2. Add a named factory to the appropriate `error::msg::*` module. **No multi-line inline `format!` at the call site** — `grep -n "format!(" crates/axle_sema/src/error` should return zero matches in walker code.
3. Wire the call site to the factory. Test with a focused `.axle` reproduction in `tests/diag/`.
4. Update §3 of this document.

### 4.2 Centralization rules

- Error message strings live in `axle_codegen::error::msg::` (codegen) or `axle_sema::error::msg::*` (sema). Nowhere else.
- ABI / runtime symbol names: `axle_common::abi::*` only.
- LLVM label strings: `axle_codegen::labels::*` factories.

These three rules are enforced by the reviewer agent and by grep checks in CI.

### 4.3 Did-you-mean / suggestions

Sema's name-resolution diagnostics (`E0002`, `E0014`, `E0015`, `E0016`, `E0017`) compute Levenshtein distance against the in-scope identifiers and propose the closest match if the distance is ≤ 2. The threshold and the candidate set live in `crates/axle_sema/src/error/msg/name.rs`.

### 4.4 Multi-span diagnostics

`ariadne` supports multiple labels per diagnostic. The convention: one primary label at the offending span, secondary labels for context (the prior consume site for `E0501`, the declaration site for `E0004`, the loop header for `E0008`). The factory shape is `with_label(primary).with_label(context)`.

---

## 5. Validation criteria

- [x] Every variant of `axle_sema::error::ErrorCode` has at least one factory minting it.
- [x] No multi-line inline `format!` in walker code (grep clean).
- [x] All ABI / label / message constants centralized.
- [ ] Renumbering migration complete (legacy `Exxxx` codes retired from sema; only renumbered codes survive).
- [ ] Warnings routed through `Wxxxx` namespace consistently.

The last two items are tracked in `.claude/roadmap/remaining.md`.
