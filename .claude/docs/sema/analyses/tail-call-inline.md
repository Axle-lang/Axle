# `tail_call` + `inline_decision`

Two analyses producing hints for codegen.

## `hir_analyses/tail_call.rs`

Detects whether a `return` is in tail-call position: `return callee(args)` where `callee(args)` is the function's last act (no pending cleanup, no defer). The pass only considers the canonical `Return(Some(Call(_)))` HIR shape — wrapped tail calls (e.g. `return f() + 0;`) are not normalised back into tail position.

The pass detects the sites into `program.tail_call_sites: HashSet<HirNodeId>`. A second analysis, `call_effects`, then **projects** that set onto each call node: `HirCallExpr.effect.tail_position` becomes `TailPosition::Tail`. Codegen reads the per-node field (no map lookup) and emits the LLVM `tail` qualifier on the matching call instruction — "sema decides, codegen reads" (CONV-001). See [`lowering-stamps.md`](lowering-stamps.md) for the `call_effects` projection.

LLVM can then do **tail call optimisation**: reuse the current frame instead of pushing a new one.

### Relation to TRE

This analysis is the *hint*; the HIR-side rewriter that turns terminal recursion into an explicit loop is `self_tail_call` (TRE) — see [`../transforms/tail-call-tre.md`](../transforms/tail-call-tre.md). When a function qualifies for TRE, the recursion is removed outright; for the calls TRE can't convert (non-tail, mutual, ineligible), the `tail` qualifier is all the help LLVM gets.

## `hir_analyses/inline_decision.rs`

Decides whether a function should be inlined at its call sites. A
three-tier rule (`decide`):
- `Always` — trivial shapes (single-return-leaf, thin wrapper,
  branch-then-return).
- `Hint` — bodies with ≤ `INLINE_HINT_STMT_THRESHOLD` top-level
  statements that don't qualify for `Always`, **or** any function the
  source marked `inline fn` (the keyword escalates the hint to ≥ `Hint`).
- `None` — anything larger, plus `is_native` / `is_async` functions.

Stored on `HirFunction.inline_hint: InlineHint`. Codegen attaches `alwaysinline` / `inlinehint` / (nothing) on the LLVM declaration.

```rust
pub enum InlineHint {
    None,    // nothing: LLVM's cost model decides (default)
    Hint,    // inlinehint attribute
    Always,  // alwaysinline attribute
}
```

## Why sema decides rather than LLVM alone

LLVM has its own inliner and inline-hint heuristics, but its decisions are IR-based (LoC, callee complexity). Sema computes the hint at HIR level — recognising the trivial Axle-specific shapes (single-return-leaf, thin wrapper, branch-then-return; e.g. trivial stdlib ctors) — so codegen stamps `alwaysinline` / `inlinehint` without re-deriving the shape.

## See also

- [`effects.md`](effects.md) — may_throw + purity (consumed by inline_decision)
- [`../transforms/structural.md`](../transforms/structural.md) — `inline_trivial` transform (different: body substitution, not attribute)
- [`../../codegen/optimization/attrs-fn.md`](../../codegen/optimization/attrs-fn.md) — attr emission

## Pourquoi il n'y a pas de tier `Never`

À `-O0` le seul inliner qui tourne est `always-inline`, donc aucun modèle de
coût ne peut peser la croissance de code contre l'appel supprimée : un budget
transitif n'y a rien à quoi se raccrocher. Mesuré, seuil par seuil :

| geste | effet mesuré à `-O0` |
|---|---|
| démoter `StringBuilder.append` (propre 6, étendu 17) | `churn` **+157 %** |
| démoter `StringBuilder._writeI64` (propre 15, étendu 31) | `int_format` **+22 %** |
| démoter `hashStringSeeded` (propre 14, étendu 124) | `strmap_intensive` **+7,6 %** |
| *ajouter* un corps au tier `Always` (seuil 16 → 48) | `hashmap_mixed` **+15,7 %** |

La dernière ligne est la plus instructive : inliner **plus** coûte aussi, un
gros corps replié dans une boucle chaude payant davantage en I-cache que
l'appel qu'il remplace. Le tier `Always` est donc calibré, pas conservateur par
défaut.

Et aucun plafond de taille ne sépare les deux extrêmes : `hashStringSeeded`
vaut 124, `StringBuilder.appendChar` 122. Un `noinline` utile doit donc porter
sur autre chose que la taille — d'où le critère de garde amortie, qui ne peut
mordre qu'à `-O1`+.

**Protocole de mesure.** Un harnais qui fait toujours tourner A en premier a
donné +1,7 % sur des binaires **identiques**. Alterner l'ordre à chaque passe,
et valider le harnais sur une paire identique avant de lui faire confiance : il
doit répondre « bruit ». Étendue par passe observée : ±20 %, biais résiduel ~1 %.
