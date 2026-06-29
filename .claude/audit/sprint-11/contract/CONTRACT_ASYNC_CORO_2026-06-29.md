# Contrat sema↔codegen — Async/Coro

**Date:** 2026-06-29
**Lens:** Frame layout / segment indices / owned-string-offset table que sema produit et que codegen consomme — vérification que chaque fait stampé est lu sans re-dérivation, et que tout captif heap est libéré au teardown.

---

## Résumé

Le pipeline async est fonctionnellement correct sur le chemin nominal : `async_frame`, `effective_return_type = I64`, `async_owned_string_fields` et `HirAwait::runtime` sont tous stampés par sema et lus — non re-dérivés — par codegen (CONV-001 respecté sur ces quatre axes). Le teardown runtime via `teardown_coro_frame` est déclenché sur les trois sorties (completion, exception, cancel) et protège les offsets hors-bornes par un guard arithmétique. Aucun UAF ou leak sur le chemin documenté.

Deux contract-holes S2 méritent correction : (a) la branche `other =>` avec `debug_assert!` dans `emit_suspension` constitue un fallback silencieux en release qui produit un nœud HIR valide mais sémantiquement faux pour tout handle qui ne serait ni `Future<T>` ni `Task<T>` ; (b) le message `CORO_CREATE_NOT_LOWERED` est réutilisé pour un OOB de field-index dans `owned_string_offsets_global`, masquant un éventuel drift sema↔codegen.

Trois dettes S3 : hardcoding `i + 1` pour les indices de paramètres (re-dérivation implicite du layout frame), absence d'assertion sur `cc.args.len()`, et un label LLVM dupliqué dans `await_timeout`.

---

## Matrice de couverture

| Fait stampé (sema) | Champ HIR | Fichier de stampage | Consommateur codegen | Fichier codegen |
|---|---|---|---|---|
| Frame TypeId | `HirCoroCreate::frame_type` | `async_lowering/mod.rs:136` (CallSites) | `resolve_struct_type(cc.frame_type)` | `coro_create.rs:24` |
| Resume FunctionId | `HirCoroCreate::resume` | `async_lowering/mod.rs:137` | `mcg.functions.get(cc.resume.0)` | `coro_create.rs:89` |
| Effective return = I64 | `HirFunction::effective_return_type` | `async_lowering/mod.rs:104` | `effective_return_type(f)` (lit le champ) | `functions/return_policy.rs:23` |
| Frame TypeId sur la fn | `HirFunction::async_frame` | `async_lowering/mod.rs:105` | `promote_main_signature` lit `async_frame.is_some()` | `hir/program/function.rs:435` |
| Indices string possédées | `HirFunction::async_owned_string_fields` | `async_lowering/mod.rs:106` | null-init + `owned_string_offsets_global` | `coro_create.rs:55,85` |
| Verb d'attente (Coro/Thread) | `HirAwait::runtime` | `segments.rs:225-226` | `match runtime { Coro => CORO_AWAIT, Thread => THREAD_AWAIT }` | `await_op.rs:43-46` |
| Slot pend (index de champ) | `HirLValue::Field { index: pend_idx }` | `segments.rs:162-169` (pend store) | Traité comme un Field access standard par le dispatcher | `mem/index/…` |
| Slot pend (re-entry read) | `HirExprKind::Field { index: pend_idx }` | `segments.rs:219` | idem dispatcher | — |
| State DONE | `HirExprKind::IntLiteral(ASYNC_STATE_DONE)` | `rewrite.rs:91` | SSOT `axle_common::abi::ASYNC_STATE_DONE` partagé | `coro_scheduler.rs:328` |

---

## Findings

### F-01 — S2 : `debug_assert!` silent fallback dans `emit_suspension` pour handle inattendu

**Fichier :** `crates/axle_sema/src/hir_passes/async_lowering/segments.rs:225-238`

```rust
let (result_ty, runtime) = match &handle_ty {
    HirType::Future(t) => ((**t).clone(), AwaitRuntime::Coro),
    HirType::Task(t)   => ((**t).clone(), AwaitRuntime::Thread),
    other => {
        debug_assert!(
            false,
            "emit_suspension: handle type is not Future/Task: {:?}. …",
            other
        );
        (HirType::Unit, AwaitRuntime::Coro)  // ← fallback silencieux en release
    }
};
```

En release (`-O`), un `handle_ty` inattendu (Io/Offload/Timer hypothétique, ou tout autre type si un check amont manque) produit sans bruit :
- `result_ty = HirType::Unit` : la valeur de retour est perdue, le narrow ne fait rien de visible ;
- `runtime = AwaitRuntime::Coro` : codegen émet `axle_coro_await` sur un handle qui n'est ni un coroutine ni un timer, ce qui déclenche `WrongVerb` ou `Missing` en runtime, levant une `IllegalStateException` — un diagnostic confus pour l'utilisateur.

La branche doit retourner une `SemanticError` propagée (E0xxx à allouer) ou, si l'invariant est censé être non-atteignable après les checks amont, un `internal_err` codegen (pas un `debug_assert` qui ne tire pas en production).

**Risque :** Miscompile silencieux (valeur perdue) + bad-runtime-verb + mauvais diagnostic.

---

### F-02 — S2 : `CORO_CREATE_NOT_LOWERED` utilisé pour un OOB de field-index

**Fichier :** `crates/axle_codegen/src/hir_codegen/concurrency/coro_create.rs:155-158`

```rust
let off = td
    .offset_of_element(&frame_st, idx)
    .ok_or_else(|| internal_err(msg::CORO_CREATE_NOT_LOWERED))?;
```

`offset_of_element(&frame_st, idx)` retourne `None` quand `idx` est hors-bornes pour `frame_st`. Le message choisi est `"internal: CoroCreate reached codegen before the coroutine lowering is wired"`, qui décrit un scénario entièrement différent (dispatcher atteint avant que le lowering coro soit câblé). Le vrai scénario ici est un drift entre les indices de `async_owned_string_fields` (stampés par sema) et le nombre de champs du struct LLVM (construit par codegen). Ce drift est théoriquement non-atteignable si sema et codegen sont cohérents, mais quand il survient, le message détourne le diagnostic de sa vraie cause.

Le même message est réutilisé deux autres fois dans le même fichier (lignes 54 et 93) pour des scénarios corrects (HirFunction out-of-range, LLVM function out-of-range). La réutilisation à la ligne 157 est la seule à être sémantiquement fausse.

**Recommandation :** Dédier un message, par exemple dans `error/msg/invariants.rs` :
```rust
pub const OWNED_STR_FIELD_INDEX_OOB: &str =
    "internal: async_owned_string_fields index out of range for frame struct — \
     async_lowering stamped a stale field index (sema↔codegen layout drift)";
```

---

### F-03 — S3 : Hardcoding `i + 1` pour les indices de params dans le frame (re-dérivation implicite)

**Fichier :** `crates/axle_codegen/src/hir_codegen/concurrency/coro_create.rs:67-78`

```rust
for (i, arg) in cc.args.iter().enumerate() {
    let value = cg.lower_expr(arg)?;
    let idx = (i + 1) as u32;   // ← re-dérivation du layout frame
    let gep = cg.mcg.builder.build_struct_gep(frame_st, frame_ptr, idx, …)?;
    cg.mcg.builder.build_store(gep, value)?;
}
```

Codegen re-dérive le fait "les paramètres démarrent au champ 1" sans lire un champ stampé sur `HirCoroCreate` ou `HirFunction`. Le contrat est documenté (`frame.rs` : champ 0 = `__state`, champs 1..=P = params), mais il n'est pas verifiable mécaniquement depuis codegen. CONV-001 (violation légère) : si sema ajoutait un champ prologue avant les params (e.g., un compteur de cycles), codegen écrirait silencieusement les args au mauvais endroit.

La solution la plus conservative est d'ajouter un `debug_assert_eq!` comparant `cc.args.len()` au nombre de params de `hir_fn` (accessible via `cg.hir.functions.get(cc.resume.0)`) pour rendre explicite l'hypothèse. La solution CONV-001-stricte serait de stamper les indices de champ des paramètres sur `HirCoroCreate` (comme les pend-slots ont un index stampé), mais c'est une refonte plus lourde.

---

### F-04 — S3 : Absence d'assertion sur `cc.args.len()` vs nombre de paramètres

**Fichier :** `crates/axle_codegen/src/hir_codegen/concurrency/coro_create.rs:67`

Le contrat implicite est `cc.args.len() == hir_fn.params.len()` (les args proviennent de l'appel original, type-checké par sema). Aucune assertion ne le vérifie. Un bug sema produisant un `CoroCreate` avec un mauvais nombre d'args initialiserait trop peu (champs params non-nulls dans un frame recyclé) ou trop (champ local ou pend écrasé). Le risque est faible (type-check fort amont) mais l'absence de guard laisse le contrat implicite.

**Recommandation :**
```rust
// Avant la boucle de chargement des args :
let hir_fn = cg.hir.functions.get(cc.resume.0 as usize)
    .ok_or_else(|| internal_err(msg::CORO_CREATE_NOT_LOWERED))?;
debug_assert_eq!(
    cc.args.len(), hir_fn.params.len(),
    "CoroCreate arg count mismatch: {} args for {} params — sema should have \
     type-checked the call",
    cc.args.len(), hir_fn.params.len()
);
```

---

### F-05 — S3 : Label LLVM dupliqué `LL_CORO_AWAIT_CALL` dans `await_timeout`

**Fichier :** `crates/axle_codegen/src/hir_codegen/concurrency/await_op.rs:160`

```rust
let v_site = cg.mcg.builder.build_call(
    await_fn,
    &[handle.into()],
    labels::LL_CORO_AWAIT_CALL,   // ← même label que dans await_expr
)?;
```

`LL_CORO_AWAIT_CALL = "coro.await"` est utilisé à la fois dans `await_expr` (`await_op.rs:54`) et dans la branche consume de `await_timeout` (`await_op.rs:160`). Dans une fonction qui contient les deux (une machine async avec `timeout` ET un `await` normal dans la même passe), LLVM génèrera `coro.await` et `coro.await1` dans l'IR, rendant le dump moins lisible. Le comportement est correct (LLVM déduplique les noms), mais l'intention est obscurcie.

**Recommandation :** Ajouter dans `labels.rs` :
```rust
pub const LL_AWAIT_TIMEOUT_CORO_CALL: &str = "await.timeout.coro";
```
Et utiliser ce label à la ligne 160.

---

### F-06 — S4 : Double match pattern redondant dans `normalize.rs:hoist_in_expr`

**Fichier :** `crates/axle_sema/src/hir_passes/async_lowering/normalize.rs:119-126`

```rust
fn hoist_in_expr(&mut self, e: &mut HirExpr, out: &mut Vec<HirStmt>) {
    if let HirExprKind::Await(_) = &e.kind {
        // On est déjà dans le branch Await — ce second `if let` est redondant.
        if let HirExprKind::Await(a) = &mut e.kind {
            self.hoist_in_expr(&mut a.future, out);
        }
        …
    }
```

Le second `if let HirExprKind::Await(a) = &mut e.kind` est toujours vrai à l'intérieur du premier bloc (puisqu'on y est entré). La double vérification n'est pas un bug mais du bruit. Peut être simplifié en un seul match mutable :

```rust
if let HirExprKind::Await(a) = &mut e.kind {
    self.hoist_in_expr(&mut a.future, out);
    …
}
```

---

### F-07 — S4 (observation) : `AwaitTimeout` hardcode `CORO_AWAIT` sans commentaire justificatif

**Fichier :** `crates/axle_codegen/src/hir_codegen/concurrency/await_op.rs:156`

```rust
let await_fn = cg.declare_runtime_fn(symbol::CORO_AWAIT, await_ty)?;
```

`AwaitTimeout` drive uniquement des coroutines (le spec interdit `.timeout(ms)` sur un `Task<T>` — `async_check` rejette la surface). Le code est donc correct, mais l'absence de commentaire laisse le lecteur se demander pourquoi `CORO_AWAIT` est hardcodé ici alors que `await_expr` dispatche dynamiquement. Un commentaire référençant la restriction du spec lèverait l'ambiguïté.

---

### F-08 — Observation (non-finding) : La séquence null-init des owned-string fields est correcte et complète

**Fichier :** `crates/axle_codegen/src/hir_codegen/concurrency/coro_create.rs:46-65`

La null-initialisation des champs `async_owned_string_fields` avant le premier resume est le mécanisme correct pour protéger contre les double-free sur un frame recyclé (`frame_pool`). Elle couvre exactement les champs déclarés `owns_ffi_string` par sema dans `frame.rs:105`. Les autres champs (HeapOwned, pend slots) sont protégés par construction (écrit avant lecture dans la machine) — aucun null-init supplémentaire n'est requis.

Le guard dans `teardown_coro_frame` (`runtime/src/thread.rs:349-364`) vérifie que chaque offset est dans `[0, frame_size - 8]` avant de dereférencer, protégeant contre un descriptor corrompu. Testé par `test_teardown_ignores_offset_past_frame_end`. Sain.

---

### F-09 — Observation (non-finding) : `promote_main_signature` préserve `I64` sur async même en fallback codegen

**Fichier :** `crates/axle_hir/src/program/function.rs:434-444` + `crates/axle_codegen/src/hir_codegen/functions/return_policy.rs:23-35`

La fonction codegen `effective_return_type(f)` appelle `f.promote_main_signature()` comme fallback quand `effective_return_type == Unit` (test fixtures sans la passe d'analyse). `promote_main_signature` vérifie `async_frame.is_some()` en priorité et retourne `I64`, ce qui préserve le contrat `i64 (ptr)` ABI même dans les tests qui bypassent la pipeline sema complète. Testé par `test_promote_main_signature_async_resume_stays_i64`. Sain.

---

### F-10 — Observation (non-finding) : `into_dispatch` en reverse → arm 0 en outermost if

**Fichier :** `crates/axle_sema/src/hir_passes/async_lowering/segments.rs:327-361`

La boucle `for k in (0..self.arms.len()).rev()` assemble la chaîne if-else en order inverse : arm 0 (état initial, le plus fréquent) devient le `if` le plus externe, arm N (le dernier état) le plus profondément imbriqué. La performance du dispatch à la première entrée est donc optimale sans nécessiter une passe de réordonnancement. Sain.

---

## Canaux de drift

| Canal | Localisation | Risque | Statut |
|---|---|---|---|
| Field index `i+1` pour params (re-dérivation) | `coro_create.rs:70` | Miscompile silencieux si frame layout change | S3 — dette |
| `CORO_CREATE_NOT_LOWERED` pour OOB offset | `coro_create.rs:157` | Mauvais message sur drift index | S2 — message incorrect |
| `debug_assert!` fallback `(Unit, Coro)` | `segments.rs:228-237` | Valeur perdue + bad verb en release | S2 — contract hole |
| Pas d'assertion `cc.args.len()` | `coro_create.rs:67` | Init silencieusement incomplète si args count drifted | S3 — guard manquant |
| Label dupliqué `LL_CORO_AWAIT_CALL` | `await_op.rs:160` | IR moins lisible, pas de correctness issue | S3 — label |
| `AwaitTimeout` `CORO_AWAIT` sans commentaire | `await_op.rs:156` | Confusion lecteur (pas de bug) | S4 |

---

## Synthèse priorisée

### S2 — À corriger (deux contract-holes)

**F-01** (`segments.rs:228-237`) — La branche `other =>` avec `debug_assert!` laisse passer en release un handle de type inconnu avec un fallback silencieux `(Unit, Coro)`. Ce n'est atteignable qu'en cas de drift sema (check amont manquant ou nouveau type de handle non prévu), mais quand ça arrive la valeur est perdue et le verb est faux sans diagnostic utile. Remplacer par un retour d'erreur explicite (soit `SemanticError` dans les checks amont, soit `internal_err` dans le segmenteur s'il est considéré non-atteignable).

**F-02** (`coro_create.rs:157`) — `CORO_CREATE_NOT_LOWERED` utilisé pour "field index OOB in owned_string_offsets_global" masque un potentiel drift sema↔codegen entre `async_owned_string_fields` et le struct LLVM. Dédier un message `OWNED_STR_FIELD_INDEX_OOB`.

### S3 — À documenter / garder en vue

**F-03** (`coro_create.rs:70`) — `i + 1` est une re-dérivation implicite du layout frame (CONV-001 mild). Ajouter un `debug_assert_eq!` param count pour rendre l'hypothèse explicite.

**F-04** (`coro_create.rs:67`) — Pas d'assertion sur `cc.args.len()`. Ajouter la guard (voir F-03).

**F-05** (`await_op.rs:160`) — Label dupliqué `LL_CORO_AWAIT_CALL`. Ajouter `LL_AWAIT_TIMEOUT_CORO_CALL`.

### S4 — Nettoyage idiomatique

**F-06** (`normalize.rs:119-126`) — Double match redondant ; simplifier.

**F-07** (`await_op.rs:156`) — Ajouter un commentaire référençant la restriction spec sur `AwaitTimeout`.
