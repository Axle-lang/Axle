# Perf HIR — Inline & TRE

**Lens:** perf
**Périmètre:** `hir_passes/inline_trivial/`, `hir_passes/self_tail_call/`,
`hir_analyses/inline_decision.rs`

---

## Faits établis — l'inline HIR n'a plus de valeur runtime

**« Shape 4 ».** `inline_decision::decide` stampe `InlineHint::Always` sur
**tout corps non-récursif, non-arena, `body_size ≤ 16`** (seuil
`INLINE_ALWAYS_STMT_THRESHOLD = 16`, `axle_common/src/limits.rs:172`, lu
`hir_analyses/inline_decision.rs:137` et `:389`).

**L'`AlwaysInliner` LLVM tourne dès -O0** — le spec partagé par `O0` et `O1` est
`"always-inline,mem2reg,sroa,early-cse,simplifycfg"`
(`axle_codegen/src/config.rs:192`, verrouillé par
`pass_pipeline_spec_is_canonicalization_below_o2`, `:301`).

Donc getters et petits helpers sont **déjà inlinés au binaire**, à tous les
niveaux. Ce qui reste des findings inline est un bénéfice *sema-amont*
hypothétique (rendre la forme inlinée visible à `licm` / `cse` /
`peephole_cleanup`) : **à mesurer avant d'investir**.

**Le mode LSP reste intact.** `PipelineConfig::for_lsp()`
(`hir_passes/pipeline.rs:282`) met `inline_trivial = false` (`:284`) et
`self_tail_call = false` (`:304`), asserté `:442` ; le retirer casserait le
hover sur les identifiants inlinés.

---

## État par finding

| # | Finding | État |
|---|---|---|
| P2-c | Gate de pureté des args | **OUVERT, M** — gain sema-amont seul |
| P3-b | Callee méthode jamais inliné | **OUVERT, L** — impact atténué |
| P3-c | Trivial multi-statements | **OUVERT, M** — marginal |
| P3-e | Récursion mutuelle tail | **OUVERT, L** — roadmap |

La TRE expression-bodied est livrée : le helper `single_tail_value(&HirBlock)`
(`hir_passes/self_tail_call/mod.rs:221`) accepte soit l'unique `Return(Some)`
soit `HirBlock.result` quand `stmts` est vide, ce que LLVM ne capte pas de
lui-même. Les trois gates d'inline/TRE ne sont
plus bloqués par `body.result.is_some()`.

---

## Ordre d'attaque restant

1. **P2-c** (args read-only single-use) puis **P3-c** — gain sema-amont
   seulement. **Mesurer d'abord** (`--emit=llvm` + `axle bench`).
2. **P3-b / P3-e** — roadmap, effort L, faible fréquence.
