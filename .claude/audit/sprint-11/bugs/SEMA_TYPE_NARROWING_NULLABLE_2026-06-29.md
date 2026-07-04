# Bugs — Narrowing type/nullable

**Date:** 2026-06-29
**Lens:** Bug-hunt — soundness of flow-sensitive type narrowing (`is` smart-cast) and
nullable narrowing (`T | null` → `T`). Hunting unsound narrowing that survives a branch
join, leaks across siblings, is not reset after reassignment, or mishandles `as`/`is`/
`&&`/`||`/`??`/loop-carried flow — anything that lets a null-deref or a wrong-type/wrong-
dispatch access reach codegen. Consolidation audit: Read-only, no code edits.

---

## Résumé

The narrowing machinery is, on the soundness axis, **solid**. The frame-stack discipline
(`TypeScope` / `NullScope`, both `push`/`pop` symmetric, `clear`/`clear_non_null` spanning
*every* frame) structurally prevents the headline failure modes this lens targets:
narrowing established in a then-branch never leaks to the join or to siblings, and a
reassignment inside a nested block correctly clears a proof established in an outer frame.
The `as`-downcast gate is sound: it is accepted only when the source already *reads* as the
target subclass through an `is` proof (an identity reinterpret); an unproven `Parent as
Child` — including the nullable-wrapped `Animal? as Dog?` form — is rejected, because
`peel_class_id()` recurses through `Nullable` so `classify_user_cast` sees the real class
pair before the pointer-`Reinterpret` fallback can fire.

I found **no S1/S2 unsoundness** (no false-negative that accepts a null-deref or a
wrong-type memory access). What I did find is **2 S3 items**: one real correctness
limitation (a combined nullable+`is` narrowing silently drops the `is` proof → wrong static
dispatch and a rejects-valid downcast), and one latent-trap asymmetry (compound / inc-dec
assignment skips the narrowing invalidation that plain `=` performs — currently sound, but
a soundness landmine if the numeric-nullable or operator-overload surface ever grows). The
rest of this report documents the **verified-sound** paths explicitly (the `## Doublons`
section) so the next auditor does not re-flag them — several of them *look* like bugs.

**Verdict: NEEDS WORK** (0 S1/S2, 2 S3). Neither S3 corrupts memory; both are correctness /
maintainability. No blocker.

---

## Findings

### [S3-001] `nullable_smart_cast` masks the `is`-narrowing for a `T | null` class binding

**File:** `crates/axle_sema/src/hir_builder/expr/leaves/identifier.rs:46-54`
(`nullable_smart_cast` body at `:95-123`, `narrowed_read_type` at `:125-138`)

**Severity:** S3 — wrong static dispatch + rejects-valid downcast. **Not** memory-unsound
(the peeled type is the *declared* non-null inner, so no null-deref and no widening).

**What happens.** In `identifier::check`, the nullable smart-cast runs *first* and returns
early:

```rust
if let Some(unwrapped) = nullable_smart_cast(ctx, &kind, &sym.ty, span) {
    return unwrapped;                       // <-- early return, line 47
}
let ty = narrowed_read_type(ctx, &kind, sym.ty);   // is-narrowing — never reached above
```

When a binding is **both** nullable **and** `is`-narrowed — e.g. `x : Shape | null` inside
`if (x != null) { if (x is Square) { … } }` — `nullable_smart_cast` fires (x proven
non-null), peels to the *declared inner* `Shape`, and returns. The `type_scope` proof
`x is Square` recorded by `type_propagate` is never consulted, because `narrowed_read_type`
is dead code on this path.

**Consequences (both real, neither a crash):**
1. **Wrong static dispatch.** `x.area()` in that scope resolves against `Shape` (the base
   body), not the proven `Square` override. Dispatch is static (no vtable — see
   `type-narrowing.md`), so the binary calls `Shape.area` though the source proved `Square`.
   If `Shape.area` is abstract/absent it instead becomes a resolution error.
2. **Rejects-valid downcast.** `let s = x as Square` in that scope: the source reads as
   `Shape` (peeled), so `coerce::type_ops::classify_user_cast(Shape, Square)` →
   `Reject(Downcast)` → `downcast_without_is_proof` (`type_ops.rs:94-95, 229-231`) — even
   though a covering `is Square` is in scope. The user did everything right and is refused.

**Why it's only S3.** The peeled type is `Shape` (the declared inner, never a *wider* or
*sibling* type), and x is genuinely non-null here, so there is no null-deref and no
wrong-type *memory* access — only a sub-optimal/incorrect *dispatch decision* and a
spurious diagnostic. No S1/S2.

**Fix sketch.** Compose the two narrowings instead of short-circuiting: when the binding is
nullable-proven-non-null, feed the peeled inner type through the same strict-subclass
`is`-narrowing logic before wrapping in `CastKind::NullableUnwrap` — i.e. let
`nullable_smart_cast` consult `type_scope.narrowed(key)` and, if it proves a strict subclass
of the peeled inner, peel to *that* subclass. Keep the downward-only guard from
`narrowed_read_type:134-135`.

**(à confirmer)** whether a combined `T | null` + `is Sub` narrowing is an intended
supported scenario for v1, or a deliberately-deferred limitation (the `## Limits` sections
of both narrowing docs list "no smart-cast on fields" but are silent on the
nullable×subclass *combination*). If deferred, this is a doc gap rather than a code bug.

---

### [S3-002] Compound (`+=`, `|=`, …) and inc/dec assignment do not invalidate narrowing

**File:** `crates/axle_sema/src/hir_builder/expr/assignment.rs`
— arith compound `:116-136`, bit compound `:138-172`, `inc_dec` `:285-315`.
Contrast: plain `assign` invalidates at `:53-54`; `logical_compound` at `:252-253`.

**Severity:** S3 — latent trap. **Currently sound**; flagged for defense-in-depth, not as a
live miscompile.

**What happens.** `assign` and the short-circuit family clear the narrowing of the
reassigned binding:

```rust
invalidate_null_narrowing(ctx, &lv, &rhs);   // assign, line 53
invalidate_type_narrowing(ctx, &lv);         // assign, line 54
```

The **arith/bit compound** branches and **`inc_dec`** emit their `HirCompoundExpr` /
`HirIncDecExpr` and return *without* either `invalidate_*` call. So `x += v`, `x |= v`,
`x++` leave any `is`/non-null proof on `x` in place.

**Why it is sound today (verified, not assumed):**
- *Null narrowing:* no arithmetic, bitwise, or inc/dec operation can turn a non-null value
  into `null`. If `x` was proven non-null, it stays non-null after `x += v`. Keeping the
  proof is correct.
- *Type narrowing:* a compound arith/bit operand must pass the numeric/integer assignability
  gate (`:122`, `:153`); a class binding (the only thing `is`-narrowing tracks) is not
  numeric, so the two never co-occur on a well-typed program.

**Why it is still worth recording (the trap).** The invalidation policy is *split by
syntactic form* rather than by *value semantics*. The moment the language grows either
(a) a `T | null` numeric path where a compound could route through a null-producing helper,
or (b) operator overloading on class types (making `obj += d` legal and able to rebind/return
a different subclass), this asymmetry becomes a **silent unsound stale narrowing** — exactly
the "narrowing not reset after reassignment" failure this lens hunts, just not reachable yet.

**Fix sketch.** Make invalidation form-independent: call `invalidate_null_narrowing` /
`invalidate_type_narrowing` from a single choke point that every reassigning lowering
(`assign`, `compound` arith, `compound` bit, `logical_compound`, `inc_dec`) routes through —
e.g. at the point each builds its `HirLValue`. For inc/dec and arith/bit the calls are no-ops
on today's well-typed programs, so the change is behaviour-preserving now and future-proof.

**(à confirmer)** whether operator overloading / nullable-numeric compounds are on the v1
roadmap; if explicitly out of scope forever, downgrade to S4.

---

## Doublons

Paths that *look* suspicious under this lens but are **verified sound** — recorded so a
future narrowing audit does not re-open them (mirrors the recurring-false-positive notes in
project memory, e.g. `refcount-shared-aliasing-sound`).

- **`invalidate_null_narrowing` keeps the proof on a non-null RHS** —
  `assignment.rs:71-82`. `if may_be_null { clear }` only, where `may_be_null` is
  `Nullable` type **or** `NullLiteral` kind. **Sound:** the RHS is lowered with the current
  narrowing in scope, so `x = y` where `y` is proven non-null yields a `value.ty` of `T`
  (or a `CastKind::NullableUnwrap` read, also typed `T`) → not cleared → `x` stays non-null,
  which is *correct*. A possibly-null RHS (`Nullable` or literal `null`) clears. Verified the
  self-assign (`x = x`), the `x = x.next` cases, and the lower-before-invalidate ordering
  (`:36-37, 53`) — all sound. Do not flag.

- **Nullable-wrapped downcast `Animal? as Dog?`** — `type_ops.rs:89-105, 219-234` +
  `axle_hir/src/ty/peel.rs:peel_class_id` (recurses through `Nullable`). **Sound:**
  `classify_user_cast` peels both sides to the real class ids and returns `Reject(Downcast)`
  *before* the structural `classify_cast` pointer-`Reinterpret` arm
  (`type_ops.rs:329, 356-357`, where `is_reinterpretable_ptr` *does* include `Nullable`)
  can be consulted. No unproven downcast slips through the nullable wrapper. Do not flag.

- **Branch-join / sibling leak** — `if_stmt.rs:31,37` (`with_narrowed_guard(false)` /
  `(true)`), `lower_ctx.rs:257-282` (push 3 frames, propagate, run, pop 3), `with_scope`
  `:225-235` (push/pop all 4 frames). **Sound:** every then/else/block/match-arm body runs
  in freshly-pushed frames popped on exit; a proof never survives the join. The negated-else
  propagation is the correct dual (De Morgan handled in both `null_propagate.rs:41-51` and
  `type_propagate.rs:55-67`). Verified push/pop symmetry on the normal (non-panic) path,
  which CONV-023 guarantees. Do not flag.

- **Reassignment in a nested block clears an outer-frame proof** —
  `null_scope.rs:79-83` / `type_scope.rs:92-96` (`clear*` iterate **all** frames, not just
  the top). **Sound** and explicitly tested
  (`null_scope.rs:148-160`, `type_scope.rs:153-164`). The `if (x != null) { if (c) { x =
  null; } x.field }` hole is closed. Do not flag.

- **`&&` / `||` at expression level do not narrow their own RHS** — `binary/logic.rs`
  (`check` touches no scope). So `if (x != null && x.f)` is *rejected* (the RHS `x.f` is
  lowered before the body guard exists, so `field_on_nullable_receiver` fires —
  `access_grp/access.rs:32-38`). This is **rejects-valid, conservative, sound** — a usability
  limitation, not a soundness bug. Likewise `if (a || b)` narrows nothing in its then-branch
  (`null_propagate.rs:27-34` handles only `And`). Do not flag as unsound.

- **`do-while` / for-loop update lowered outside the guard** — `loops.rs:88` (do-while body
  not narrowed by its trailing guard) and `:114-132` (for-init/update lowered before
  `with_narrowed_guard`). **Sound and intentional:** the guard fact only holds from the 2nd
  iteration (do-while) or after the update re-test (for), which the single-pass propagator
  doesn't model — so it conservatively does not narrow there. No loop-carried unsoundness.

- **lvalue / write path is never narrowed** — `access_grp/lvalue.rs:39-60`
  (`identifier_lvalue` reads `sym` declared type, no scope consult). Confirms the doc claim
  that writes type-check against the declared type. Sound.

- **`field_access` non-null gate vs. smart-cast peel** — `access_grp/access.rs:25-38,
  98-105`. When the receiver is a proven-non-null binding, `convert_expression` already
  peeled it to `T` via `nullable_smart_cast`, so the `matches!(receiver.ty, Nullable)` guard
  at `:32` is false and access proceeds; the explicit `is_receiver_proven_non_null` check is
  a defensive second line. No double-handling bug. Sound.

---

## Synthèse priorisée

| # | Sév | Fichier:ligne | Essence | Nature |
|---|-----|---------------|---------|--------|
| S3-001 | S3 | `expr/leaves/identifier.rs:46-54` | nullable peel returns early → `is`-proof dropped for `T \| null` class bindings | wrong static dispatch + rejects-valid downcast (no null-deref) |
| S3-002 | S3 | `expr/assignment.rs:116-185, 285-315` | compound/`inc_dec` skip the narrowing invalidation that `assign` does | sound today, latent unsound trap |

**Priorité 1 — S3-001.** Highest user-visible impact: a correct `if (x != null) { if (x is
Sub) … }` either dispatches to the wrong (base) method or refuses a legitimate `x as Sub`.
Fix is local (compose the two narrowings in `nullable_smart_cast`). Confirm intended-support
status first; if deferred, it is a `## Limits` doc gap (CONV-035) on both narrowing docs.

**Priorité 2 — S3-002.** No live defect; resolve by routing every reassigning lowering
through one invalidation choke point so the policy is value-semantic, not syntactic. Cheap,
behaviour-preserving now, removes a future-soundness landmine. Downgrade to S4 if operator
overloading and nullable-numeric compounds are permanently out of scope.

**No S1/S2.** The narrowing core is sound against this lens: no surviving narrowing leaks a
proof to a branch join, crosses to a sibling, survives a reassignment it should not, or
admits an unproven `as`/`is` downcast (incl. the nullable-wrapped form). No `.unwrap()` /
`panic!` / `Span::dummy()` / `TypeId::new(0)` observed on any narrowing path reviewed
(CONV-021/023/024/025 clean here).

**Residual questions (à confirmer, out of strict lens):**
- Can a `Local`/`Param` proven non-null be reassigned to `null` *invisibly* via a callee
  (no out-params in Axle, `mut<T>` is callee-local) or via a **closure capturing it by
  reference**? If lambdas can capture-by-ref and rebind, the narrowing would not be cleared
  at the call site — worth a targeted check of the lambda-capture lowering. No evidence of a
  by-ref capture path was seen in the files in scope.
- `null_scope.rs:5-7` module doc says frames are pushed on "`match`-arm body entry", but
  `match_expr/mod.rs:41` uses `with_scope` with **no** null/type propagation, so a match arm
  never *narrows* the scrutinee (only pushes empty frames). Doc is technically accurate about
  frames but implies a narrowing that does not occur — minor CONV-035/036 polish, conservative
  (rejects-valid), not unsound.

---

## Statut 2026-07-04

Passe de fix `7cdd0b32` — *"count null in nullable-enum exhaustiveness; compose nullable + is-narrowing"*. Preuves vérifiées par lecture directe.

**S3-001 — `nullable_smart_cast` masquait la narrowing `is` d'un binding `T | null` de classe — RÉSOLU.** Les deux narrowings sont désormais composés au lieu de court-circuiter :
- `identifier.rs:118` : `let peeled = narrowed_read_type(ctx, kind, (**inner).clone());` — l'inner épluché du `Nullable` est passé à la logique de narrowing strict-subclass avant l'enveloppe `CastKind::NullableUnwrap` (`:120-128`).
- Conséquence : un binding à la fois prouvé non-null ET prouvé sous-classe (`if (x != null) { if (x is Square) { … } }`) lit maintenant comme `Square` (le sous-type prouvé), pas comme le `Shape` déclaré. Le mis-dispatch statique et le rejet d'un `x as Square` valide (les deux symptômes S3) sont fermés.
- La garde downward-only est préservée : `narrowed_read_type` ne renvoie le type narrowé que pour un **strict subclass** (`:131-138+`), donc pas d'élargissement.

**S3-002 — compound (`+=`, `|=`, …) et inc/dec ne réinitialisent pas la narrowing — DIFFÉRÉ.** Non modifié par `7cdd0b32`. Sound aujourd'hui, comme le documente le corps du finding : aucune opération arith/bit/inc-dec ne peut transformer une valeur non-null en `null`, et un opérande compound arith/bit doit passer le gate numérique — or une narrowing `is` ne piste que des bindings de classe (non numériques), donc les deux ne co-occurrent jamais sur un programme bien typé. Le choke-point unique d'invalidation reste une amélioration defense-in-depth (à activer si l'overloading d'opérateurs ou un chemin nullable-numérique arrive). Corps conservé.

**Verdict :** le seul finding de correction (S3-001) est fermé ; S3-002 est un landmine latent sound-aujourd'hui explicitement différé. Rapport maintenu pour S3-002.
