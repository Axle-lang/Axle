# Contrat sema↔codegen — Capture de closure

**Date:** 2026-07-13
**Lens:** CONTRAT de capture de closure. Sema stampe le **set capturé**, le
**mode** de chaque capture, le **tier** de l'environnement et les **champs
co-possédés** ; le thunk codegen (`closures/mod.rs`) ne fait que
transcrire. Angle neuf : la note sprint-11 (« lambdas non descendues,
`HirCallTarget::Lambda` jamais émis, codegen `internal_err ») est
**périmée** — les closures non-async sont désormais **liftées** en
`HirFunction` top-level et le codegen émet réellement l'environnement
(malloc/alloca, GEP, store, fat pointer, refcount). On audite donc le
**vrai** contrat en place : layout d'environnement, appariement
inc/dec des refcounts, et la sûreté du tier `Stack`.

---

## Résumé

**Mise à jour majeure vs sprint-11.** Le dispatch de closure existe et est
complet :

- L'HIR porte `HirExprKind::Closure(HirClosure)` (`expr/mod.rs:476`),
  `FnValue` (`:469`), `EnvCapture(u32)` (`:482`) ; le contrat de capture vit
  dans `expr/closure.rs` (`HirClosure` `:118` : `fid`, `captures`, `env_tier` ;
  `Capture` `:81` : `source/ty/mode/refcount_on_capture` ; `EnvTier` `:39` ;
  `ClosureEnvLayout` `:26` ; `OwnedEnvField` `:104`).
- Le codegen `closures/mod.rs` émet : `lower_closure` (`:11`) construit
  l'env selon le tier stampé, store chaque capture, incrémente les
  `Shared<T>` co-possédés, assemble le fat `{code, env}` ; `lower_env_capture`
  (`:64`) lit le i-ème champ depuis le paramètre trailing ;
  `lower_drop_closure_env` (`:105`) libère l'env heap en décrémentant chaque
  champ possédé.
- **`HirCallTarget::Lambda` n'existe pas** (`call_target.rs:23-55`) — l'appel
  d'une valeur-fonction passe par `HirCallTarget::Indirect` (`:47-52`,
  split du fat pointer + env en argument trailing, `expr/calls.rs:89-93`). Le
  marqueur `LAMBDA_LEAKED_PAST_SEMA` (`stubs.rs:27`, `dispatcher.rs:214`) ne
  concerne plus que le **résidu async** `HirExprKind::Lambda(_)`, rejeté
  E0700 (`unsupported_features.rs:77-80`).
- Le corps d'une lambda non-async est **descendu par toutes les passes** : il
  est hoisté en `HirFunction` (`ctrl/lambda.rs:233-278`) donc visité comme
  toute fonction (`visitor/visit.rs:91-93`) — la crainte sprint-11
  (index_signedness/escape ne descendant pas dans le corps) est **levée**.

Le contrat « sema décide, codegen transcrit » est **globalement respecté** :
le type de struct d'environnement est dérivé identiquement des deux côtés
(mêmes `field_tys` stampés), le tier / les inc / les dec sont tous des faits
HIR (CONV-001, explicité `closures/mod.rs:165-168`).

Findings : un **canal de drift** structurellement chaud — la sûreté du tier
`Stack` repose **entièrement** sur la complétude de l'escape analysis
(S1-latent) — plus un **double source-de-type** au load de capture (S3).

---

## Matrice de couverture

| Fait | Stampé par (sema) | Lu par (codegen) | État |
|---|---|---|---|
| set capturé + ordre | `lambda_capture.rs:40` (`scan_captures`) → `HirClosure.captures` | `lower_closure` boucle `:31-54` | ✅ |
| `CaptureSource` (Local/Param/SelfRecv) | `closure.rs:55` | `read_capture_source` `:183-193` (SelfRecv → `internal_err`) | ✅ SelfRecv rejeté E0700 amont |
| `CaptureMode` (ByValueCopy Stage 1) | `closure.rs:66` | non lu (copy implicite) | ✅ Move/Borrow réservés |
| `env_tier` (Stack/Heap/Shared) | escape `promoter.rs:50-56` | `lower_closure` `:23-29` (Shared → `internal_err`) | ✅ |
| `refcount_on_capture` (inc) | escape `promoter.rs:79-87` | `lower_closure:40-53` (`emit_refcount_inc_ptr`) | ✅ |
| `ClosureEnvLayout.field_tys` | `hoist_to_function` `lambda.rs:277` → `HirFunction.closure_env` | `env_struct_type` `:169-178` (2 côtés) | ✅ dérivé identique |
| `owned_fields` (dec au teardown) | `drop_insertion/mod.rs:242-259` (`closure_env_drop`, filtre sur `refcount_on_capture`) → `DropClosureEnv` | `lower_drop_closure_env:125-159` | ✅ dérivé du même stamp que l'inc |
| slot env = param trailing | hoisting append env après user params | `env_slot = f.params.len()` `:80` | ✅ couplage |

---

## Findings

### [S1] F2 (latent) — La sûreté du tier `Stack` repose entièrement sur la complétude de l'escape analysis

**Problème.** Un `EnvTier::Stack` alloue l'environnement dans le frame
créateur via `build_entry_alloca` (`closures/mod.rs:25-27`) ; la moitié
`env` du fat pointer `{code, env}` pointe alors **dans la pile du frame
créateur**. Le tier est choisi par l'escape promoter, qui **downgrade
Heap→Stack uniquement si le `Closure` n'échappe pas** (`promoter.rs:52-56`).

**Pourquoi.** La correction dépend à 100 % de ce que l'escape analysis
détecte **toutes** les routes d'échappement d'une valeur closure : retour de
fonction, store dans un champ d'objet heap, capture dans une **autre**
closure, passage à `spawn`/`await`, insertion dans une collection. Si une
seule route est manquée, un `Closure` marqué `Stack` mais qui survit au
frame créateur laisse un `env` **dangling** → use-after-free au premier
`EnvCapture`. Le codegen n'a aucun garde-fou : il transcrit le tier stampé
(`internal_err` seulement pour `Shared`, `:28`). C'est le pire scénario
(UAF silencieux) si l'analyse d'échappement régresse.

Le sens du défaut est le bon : `env_tier` naît `Heap` au lowering du lambda
(`ctrl/lambda.rs:202`) et le `Stack` demande une preuve de confinement
(`closure.escape.is_confined()`), l'argument de closure passé à un appel
étant classé échappant d'office (`escape/collector/mod.rs:113`). Le sample
`tests/samples/compile_pass/functions/closure_capture_escaping_heap.axle`
exerce le retour de closure et la ré-invocation d'une closure antérieure —
un `Stack` échappant y segfaulterait.

**Correction.** Étendre la couverture aux routes d'échappement que le sample
n'exerce pas : capture-dans-closure et store-dans-champ-heap. Le tier
`Stack` étant une optimisation, un défaut d'analyse doit toujours **retomber
sur `Heap`** (fail-safe), jamais laisser un `Stack` échappant.

**Réf.** `crates/3-codegen/axle_codegen/src/hir_codegen/closures/mod.rs:23-29` ;
`crates/2-sema/axle_sema/src/hir_passes/escape/promoter.rs:50-56` ;
`crates/2-sema/axle_sema/src/hir_passes/escape/collector/mod.rs:86-113`.

### [S3] F3 — Double source de type au load de capture (`result_ty` vs `layout.field_tys[index]`)

**Problème.** `lower_env_capture` GEP le champ via
`env_struct_type(cg, layout.field_tys)` (dérivé du `closure_env` stampé,
`:76-82`) **mais** charge la valeur avec `map(result_ty)` — le type du
**nœud** `EnvCapture`, pas `layout.field_tys[index]` (`closures/mod.rs:95`).
Deux sources de type pour une seule opération : le GEP (offset) vient du
layout stampé, le type de load vient du nœud.

**Pourquoi.** Si `result_ty` divergeait de `layout.field_tys[index]` (les
deux sont stampés par sema au lowering du lambda, donc normalement
identiques), le `load` lirait une largeur/représentation différente de celle
stockée par `lower_closure` (`store` du `capture.ty`, `:31-39`) →
**mismatch de largeur au load** (troncature/extension silencieuse d'un
pointeur ou d'un scalaire). Le store et le load n'utilisent alors plus le
même type, cassant la garantie « les deux côtés s'accordent par identité »
que le module revendique (`:165-168`).

**Correction.** Charger avec `layout.field_tys[index]` (la même source que
le GEP et que le store), et ne se servir de `result_ty` que pour une
assertion de cohérence. Aligne la lecture sur l'écriture par construction.

**Réf.** `crates/3-codegen/axle_codegen/src/hir_codegen/closures/mod.rs:76-98`
(vs store `:20-21,31-39`).

---

## Canaux de drift

| # | Fait stampé | Passe source | Lu par codegen | Risque si divergence | Garde-fou |
|---|---|---|---|---|---|
| D1 | `refcount_on_capture` (inc) **et** `owned_fields` (dec) | promoter (un seul stamp ; `closure_env_drop` filtre dessus) | `:40-53` / `:125-159` | — | inc et dec dérivés du même champ ✅ |
| D2 | `env_tier` | escape promoter | `:23-29` | Stack échappant → env dangling → UAF | fail-safe attendu = Heap ; `internal_err` seulement pour Shared (F2) |
| D3 | `ClosureEnvLayout.field_tys` | hoisting | `env_struct_type` 2 côtés | mismatch layout store/load | dérivé **identique** des 2 côtés ✅ ; sauf le load-type (F3) |
| D4 | slot env = `f.params.len()` | hoisting (env trailing) | `:80` | mauvais paramètre lu comme env | couplage « env toujours append en dernier » — par construction ✅ |
| D5 | `CaptureSource::SelfRecv`, `EnvTier::Shared` | gates E0700 / Stage 1 | `internal_err` (`:28,191`) | — | rejets typés ✅ |

Le canal **D2** est le plus chaud : il peut mener à un UAF et n'est protégé
par aucune exhaustivité Rust — il dépend de la complétude d'une analyse.

---

## Synthèse priorisée

| Prio | ID | Sév. | Sujet | Action |
|---|---|---|---|---|
| 1 | F2 / D2 | S1 (latent) | Tier `Stack` = sûr seulement si l'escape analysis capte tous les échappements de closure | Couvrir capture-dans-closure et store-dans-champ-heap ; fail-safe = Heap |
| 2 | F3 | S3 | Load de capture typé par `result_ty`, GEP par `layout.field_tys` | Charger via `layout.field_tys[index]`, `result_ty` → assertion |

**Points sains confirmés :** le lift des lambdas non-async en `HirFunction`
fait descendre le corps par toutes les passes (crainte sprint-11 levée) ;
`env_struct_type` dérivé identiquement store/load (CONV-001) ; l'inc de
capture et le dec de teardown sont dérivés du même champ stampé
(`refcount_on_capture`), gardés par
`tests/samples/compile_pass/functions/closure_capture_shared.axle` ;
`SelfRecv`, `EnvTier::Shared`, lambda async tous rejetés par des gates
typés ; l'appel de closure passe par `Indirect` (fat pointer split), pas de
`HirCallTarget::Lambda`.

**Verdict : NEEDS WORK** — pas de bug actif confirmé, mais le canal D2 porte
un risque UAF latent sur les routes d'échappement qu'aucun sample n'exerce.
