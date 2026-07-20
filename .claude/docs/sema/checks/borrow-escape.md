# `borrow_escape` — E0513 borrows are second-class

Closes the dangling-borrow hole **without region inference**. A `borrowed` / `mut` reference is *second-class*: it
is valid only for the duration of the call that lent it. The flow lattice
(`flow/`) tracks consume / use-after-free *within* a function but
deliberately does no lifetime analysis, so a borrow that **escapes the
frame** — returned, stored into a field, stored into an array element, or
stored through a pointer — would outlive its owner with no diagnostic.
This check forbids those escape positions outright — only `own` and
`Shared<T>` may outlive the call.

A sibling rule already covers the concurrency escape: `spawn(&local)` is
**E0509** (`hir_builder::expr::dispatch::concurrency`).

## Where it lives

`crates/2-sema/axle_sema/src/hir_checks/ownership/borrow_escape.rs`, wired into
the ownership check entry (`ownership::check`) alongside `mutate` and
`flow` — it runs per user function during the blocking-check phase. It
rides `HirVisit` (the light pattern, like `closeable_check`).

## What it flags (E0513)

For every parameter that is a **reference-typed** `borrowed`/`mut`
binding (and every local that directly aliases one via `let r = p`):

| Escape position | Example | Verdict |
|---|---|---|
| Return the binding | `return p;` | E0513 (`returned`) |
| Store into a field | `self.f = p;` / `obj.f = p;` | E0513 (`stored in a field`) |
| Store into an array element | `arr[i] = p;` | E0513 (`stored in an array element`) |
| Store through a pointer | `*q = p;` | E0513 (`stored through a pointer`) |

The four escape positions map 1:1 to the assignment-target shapes
`escape_via` classifies (`HirLValue::Field` / `Index` / `Deref`, plus the
`Return` site); a `Local` / `Param` target is an in-frame rebind and is
safe.

The check keys on **reference identity** — it fires only when the
escaping expression *is* the borrow binding (a bare `Param`/`Local`).
A *value read out of* the borrow is always legal:

```axle
// copies the i32 — legal
fn ok(b : Box) : i32 {
    return b.n;
}
// E0513 — the borrow escapes
fn bad(b : Box) : Box {
    return b;
}
```

## Two deliberate exemptions (keep it non-breaking)

1. **The receiver `self` is never a borrow binding here.** `self` is
   `OwnershipKind::Borrowed`, but returning `self` for method chaining
   (the builder pattern — pervasive in the stdlib's `StringBuilder`) is
   sound: the caller owns the receiver and gets back a reference to its
   own live object. Keyed on the param name `naming::SELF_PARAM_NAME`.
2. **Only reference-typed borrows are tracked** (`is_escapable_ref`:
   `HeapOwned` / `HeapShared` / `HeapWeak` / `Borrow` / `ArenaRef` / `User`,
   and `Nullable` of those). A `borrowed i32`, `string`, `TypeParam`, or raw
   `ptr<T>` is passed by value — returning or storing it copies the value,
   never a dangling pointer. (Excluding `TypeParam` is what keeps generic
   constructors like `Pair<K,V> { constructor(k:K){ self.key = k } }`
   legal — the template body's `k` is a `TypeParam`, not a reference.)

## Limit (honest)

Only the **direct** escape positions are closed. An *indirect* escape — a
borrow laundered through an intermediate data structure, or returned
behind a `Cast` — is not tracked (the check does not peel through derived
expressions, by design: under-report rather than risk a false positive).
The reachable, common dangling shapes (return / field-store / array-store
/ pointer-store / spawn) are covered; the residue is noted in
`memory/philosophy.md`.

## Tripwires

`tests/samples/compile_fail/ownership/{return_borrow,store_borrow_in_field,let_alias_of_borrow_returned}.axle`
→ E0513. `tests/samples/compile_pass/ownership/{copy_value_out_of_borrow,return_self_chaining}.axle`
lock the two exemptions (value-copy-out stays legal; `return self` stays
legal). The stdlib's 26 `return self` sites are the end-to-end guard.

## See also

- [`../../errors/catalogue.md`](../../errors/catalogue.md) — E0513
- [`../../memory/ownership/flow-lattice.md`](../../memory/ownership/flow-lattice.md)
  — the within-function lattice this check complements
- [`../../memory/philosophy.md`](../../memory/philosophy.md) — what the
  surface does (and does not) guarantee temporally
