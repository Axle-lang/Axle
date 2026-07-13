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

- L'HIR porte `HirExprKind::Closure(HirClosure)` (`expr/mod.rs:389`),
  `FnValue`, `EnvCapture(u32)` ; le contrat de capture vit dans
  `expr/closure.rs` (`HirClosure` `:118` : `fid`, `captures`, `env_tier` ;
  `Capture` `:81` : `source/ty/mode/refcount_on_capture` ; `EnvTier` `:39` ;
  `ClosureEnvLayout` `:26` ; `OwnedEnvField` `:104`).
- Le codegen `closures/mod.rs` émet : `lower_closure` (`:32`) construit
  l'env selon le tier stampé, store chaque capture, incrémente les
  `Shared<T>` co-possédés, assemble le fat `{code, env}` ; `lower_env_capture`
  (`:88`) lit le i-ème champ depuis le paramètre trailing ;
  `lower_drop_closure_env` (`:136`) libère l'env heap en décrémentant chaque
  champ possédé.
- **`HirCallTarget::Lambda` n'existe pas** (`call_target.rs:23-55`) — l'appel
  d'une valeur-fonction passe par `HirCallTarget::Indirect` (`:47-52`,
  split du fat pointer + env en argument trailing, `calls.rs:120-137`). Le
  marqueur `LAMBDA_LEAKED_PAST_SEMA` (`stubs.rs:27`, `dispatcher.rs:159`) ne
  concerne plus que le **résidu async** `HirExprKind::Lambda(_)`, rejeté
  E0700 (`unsupported_features.rs:77-80`).
- Le corps d'une lambda non-async est **descendu par toutes les passes** : il
  est hoisté en `HirFunction` (`ctrl/lambda.rs:233-278`) donc visité comme
  toute fonction (`visitor/visit.rs:91-93`) — la crainte sprint-11
  (index_signedness/escape ne descendant pas dans le corps) est **levée**.

Le contrat « sema décide, codegen transcrit » est **globalement respecté** :
le type de struct d'environnement est dérivé identiquement des deux côtés
(mêmes `field_tys` stampés), le tier / les inc / les dec sont tous des faits
HIR (CONV-001, explicité `closures/mod.rs:8-21,68-73,164-165`).

Findings : deux **canaux de drift inter-passes** structurellement chauds —
l'appariement inc(capture)/dec(teardown) est stampé par **deux passes
distinctes** (S2-latent), et la sûreté du tier `Stack` repose **entièrement**
sur la complétude de l'escape analysis (S1-latent) — plus un **double
source-de-type** au load de capture (S3).

---

## Matrice de couverture

| Fait | Stampé par (sema) | Lu par (codegen) | État |
|---|---|---|---|
| set capturé + ordre | `lambda_capture.rs` (`scan_captures`) → `HirClosure.captures` | `lower_closure` boucle `:59-78` | ✅ |
| `CaptureSource` (Local/Param/SelfRecv) | `closure.rs:55` | `read_capture_source` `:217-227` (SelfRecv → `internal_err`) | ✅ SelfRecv rejeté E0700 amont |
| `CaptureMode` (ByValueCopy Stage 1) | `closure.rs:66` | non lu (copy implicite) | ✅ Move/Borrow réservés |
| `env_tier` (Stack/Heap/Shared) | escape `promoter.rs:36-57` | `lower_closure` `:47-55` (Shared → `internal_err`) | ✅ |
| `refcount_on_capture` (inc) | escape `promoter.rs:48-56` | `lower_closure:74-77` (`emit_refcount_inc_ptr`) | ⚠️ apparié à dec (F1) |
| `ClosureEnvLayout.field_tys` | `hoist_to_function` `lambda.rs:275` → `HirFunction.closure_env` | `env_struct_type` `:203-212` (2 côtés) | ✅ dérivé identique |
| `owned_fields` (dec au teardown) | `drop_insertion/mod.rs:114-152` → `DropClosureEnv` | `lower_drop_closure_env:166-193` | ⚠️ apparié à inc (F1) |
| slot env = param trailing | hoisting append env après user params | `env_slot = f.params.len()` `:111` | ✅ couplage |

---

## Findings

### [S1] F2 (latent) — La sûreté du tier `Stack` repose entièrement sur la complétude de l'escape analysis

**Problème.** Un `EnvTier::Stack` alloue l'environnement dans le frame
créateur via `build_entry_alloca` (`closures/mod.rs:49-51`) ; la moitié
`env` du fat pointer `{code, env}` pointe alors **dans la pile du frame
créateur**. Le tier est choisi par l'escape promoter, qui **downgrade
Heap→Stack uniquement si le `Closure` n'échappe pas** (`promoter.rs:37-39`).

**Pourquoi.** La correction dépend à 100 % de ce que l'escape analysis
détecte **toutes** les routes d'échappement d'une valeur closure : retour de
fonction, store dans un champ d'objet heap, capture dans une **autre**
closure, passage à `spawn`/`await`, insertion dans une collection. Si une
seule route est manquée, un `Closure` marqué `Stack` mais qui survit au
frame créateur laisse un `env` **dangling** → use-after-free au premier
`EnvCapture`. Le codegen n'a aucun garde-fou : il transcrit le tier stampé
(`internal_err` seulement pour `Shared`, `:54`). C'est le pire scénario
(UAF silencieux) si l'analyse d'échappement régresse.

**Correction.** Vérifier (via @tests / samples) que le collector d'escape
(`escape/collector.rs:78`, `origin.rs:98`) couvre bien toutes les routes
d'échappement de closure — en particulier capture-dans-closure et
store-dans-champ-heap. Le tier `Stack` étant une optimisation, un défaut
d'analyse doit toujours **retomber sur `Heap`** (fail-safe), jamais laisser
un `Stack` échappant. À confirmer : existe-t-il un sample compile_pass qui
force l'échappement d'un `Closure` et vérifie qu'il est bien promu `Heap` ?

**Réf.** `crates/axle_codegen/src/hir_codegen/closures/mod.rs:47-55` ;
`crates/axle_sema/src/hir_passes/escape/promoter.rs:36-57` ;
`crates/axle_sema/src/hir_passes/escape/collector.rs:78`.

### [S2] F1 (latent) — L'appariement inc(capture)/dec(teardown) est stampé par deux passes distinctes

**Problème.** L'**incrément** de refcount d'une capture `Shared<T>`
co-possédée est piloté par `capture.refcount_on_capture`
(`closures/mod.rs:74-77`), stampé par l'**escape promoter**
(`promoter.rs:48-56`). Le **décrément** correspondant est piloté par
`DropClosureEnv.owned_fields` (`closures/mod.rs:166-193`), stampé par une
passe **différente**, le **drop_insertion** (`drop_insertion/mod.rs:114-152`).

**Pourquoi.** L'invariant de correction est « chaque champ inc'é au capture
est dec'é exactement une fois au teardown » (commentaire
`closures/mod.rs:68-77,164-165`). Mais les deux ensembles sont produits par
deux passes indépendantes à partir de leurs propres critères. S'ils
divergeaient — un champ marqué `refcount_on_capture=true` absent de
`owned_fields`, ou l'inverse — on obtiendrait :
- inc sans dec → **fuite** de refcount (l'objet n'est jamais libéré) ;
- dec sans inc → **sur-décrément** → free prématuré → **use-after-free**.

Codegen ne peut pas détecter le déséquilibre : il transcrit fidèlement les
deux listes. Aucune assertion ne lie « set des inc » et « set des dec ».

**Correction.** Idéalement, dériver les deux ensembles du **même** fait
stampé (un seul champ `co_owned_shared_captures` porté sur la closure, lu à
la fois pour l'inc et le dec), plutôt que deux stamps par deux passes. À
défaut, un invariant de test (compile_pass avec closure capturant un
`Shared<T>`, exécuté sous le harnais anti-double-free `axle_cli --test
integration`) qui exerce inc puis dec et vérifie l'absence de fuite/double-free.
À confirmer : un tel sample existe-t-il déjà ?

**Réf.** `crates/axle_codegen/src/hir_codegen/closures/mod.rs:74-77,166-193` ;
`crates/axle_sema/src/hir_passes/escape/promoter.rs:48-56` ;
`crates/axle_sema/src/hir_passes/drop_insertion/mod.rs:114-152`.

### [S3] F3 — Double source de type au load de capture (`result_ty` vs `layout.field_tys[index]`)

**Problème.** `lower_env_capture` GEP le champ via
`env_struct_type(cg, layout.field_tys)` (dérivé du `closure_env` stampé,
`:105-113`) **mais** charge la valeur avec `map(result_ty)` — le type du
**nœud** `EnvCapture`, pas `layout.field_tys[index]` (`closures/mod.rs:126`).
Deux sources de type pour une seule opération : le GEP (offset) vient du
layout stampé, le type de load vient du nœud.

**Pourquoi.** Si `result_ty` divergeait de `layout.field_tys[index]` (les
deux sont stampés par sema au lowering du lambda, donc normalement
identiques), le `load` lirait une largeur/représentation différente de celle
stockée par `lower_closure` (`store` du `capture.ty`, `:59-67`) →
**mismatch de largeur au load** (troncature/extension silencieuse d'un
pointeur ou d'un scalaire). Le store et le load n'utilisent alors plus le
même type, cassant la garantie « les deux côtés s'accordent par identité »
que le module revendique (`:19-21`).

**Correction.** Charger avec `layout.field_tys[index]` (la même source que
le GEP et que le store), et ne se servir de `result_ty` que pour une
assertion de cohérence. Aligne la lecture sur l'écriture par construction.

**Réf.** `crates/axle_codegen/src/hir_codegen/closures/mod.rs:105-129` (vs
store `:43,59-67`).

---

## Canaux de drift

| # | Fait stampé | Passe source | Lu par codegen | Risque si divergence | Garde-fou |
|---|---|---|---|---|---|
| D1 | `refcount_on_capture` (inc) **et** `owned_fields` (dec) | promoter **+** drop_insertion (deux passes) | `:74-77` / `:166-193` | fuite (inc sans dec) ou UAF (dec sans inc) | aucun cross-check (F1) |
| D2 | `env_tier` | escape promoter | `:47-55` | Stack échappant → env dangling → UAF | fail-safe attendu = Heap ; `internal_err` seulement pour Shared (F2) |
| D3 | `ClosureEnvLayout.field_tys` | hoisting | `env_struct_type` 2 côtés | mismatch layout store/load | dérivé **identique** des 2 côtés ✅ ; sauf le load-type (F3) |
| D4 | slot env = `f.params.len()` | hoisting (env trailing) | `:111` | mauvais paramètre lu comme env | couplage « env toujours append en dernier » — par construction ✅ |
| D5 | `CaptureSource::SelfRecv`, `EnvTier::Shared` | gates E0700 / Stage 1 | `internal_err` (`:54,225`) | — | rejets typés ✅ |

Les canaux **D1** et **D2** sont les plus chauds : tous deux peuvent mener à
un UAF, et aucun n'est protégé par une exhaustivité Rust — ils dépendent de
la cohérence de deux passes sema (D1) ou de la complétude d'une analyse (D2).

---

## Synthèse priorisée

| Prio | ID | Sév. | Sujet | Action |
|---|---|---|---|---|
| 1 | F2 / D2 | S1 (latent) | Tier `Stack` = sûr seulement si l'escape analysis capte tous les échappements de closure | Sample forçant l'échappement → vérifier promotion `Heap` ; fail-safe = Heap |
| 2 | F1 / D1 | S2 (latent) | inc/dec refcount stampés par 2 passes ≠ ; drift → fuite ou UAF | Unifier en un seul fait stampé, ou invariant anti-double-free sur closure `Shared<T>` |
| 3 | F3 | S3 | Load de capture typé par `result_ty`, GEP par `layout.field_tys` | Charger via `layout.field_tys[index]`, `result_ty` → assertion |

**Points sains confirmés :** le lift des lambdas non-async en `HirFunction`
fait descendre le corps par toutes les passes (crainte sprint-11 levée) ;
`env_struct_type` dérivé identiquement store/load (CONV-001) ; `SelfRecv`,
`EnvTier::Shared`, lambda async tous rejetés par des gates typés ; l'appel de
closure passe par `Indirect` (fat pointer split), pas de `HirCallTarget::Lambda`.

**Verdict : NEEDS WORK** — pas de bug actif confirmé, mais deux canaux de
drift inter-passes (D1/D2) portent un risque UAF latent qui mérite un
verrouillage par sample/invariant, la feature closure étant récente
(Stage 1).
