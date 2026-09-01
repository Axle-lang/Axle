# Codegen bugs — Thunk de closure & capture d'environnement

**Date:** 2026-07-13

**Lens:** Émission de la closure capturante (`HirExprKind::Closure`,
`HirExprKind::EnvCapture`, `HirStmtKind::DropClosureEnv`) : layout du
struct d'environnement, ordre d'évaluation des captures, index du
paramètre `env` trailing, refcount des captures `Shared`, tier
d'allocation (heap/stack), et libération. Distinct de CONCURRENCY
(sprint-11, thunk de `spawn`). Ici : la lambda capturante fat
`{ code, env }`.

Scope lu :
- `crates/3-codegen/axle_codegen/src/hir_codegen/closures/mod.rs` (intégral)
- appui : `expr/calls.rs` (`lower_indirect_call`), `types_callable.rs`
  (`closure_code_fn_type`, ABI `ret (params…, ptr env)`)

---

## Résumé

Le module transcrit fidèlement les décisions sema : le struct
d'environnement est **dérivé identiquement des deux côtés** (store dans
`lower_closure`, load dans `lower_env_capture`) depuis les types de
capture ordonnés (`env_struct_type`, `:203`), donc LLVM interne un seul
type anonyme et les deux côtés s'accordent par identité — bonne
discipline. Le refcount d'une capture `Shared` co-possédée est incrémenté
au moment de la capture (`:74-77`) et matché par un dec par champ dans
`DropClosureEnv` (`:166-193`), lu sur `owned_fields` stampé (CONV-001).
Le tier `Shared` non supporté échoue fort (`internal_err`) plutôt que
d'émettre une alloc au mauvais tier.

Deux risques : (1) l'index du paramètre `env` est calculé
`f.params.len()` (`:127`) alors que la signature est déclarée sur
`read::function::abi_params(f)` (`declare.rs:33`) — deux comptes
différents dès qu'un receveur est retiré de l'ABI ; (2) un environnement
**Stack** dont la valeur fat s'échappe
(retour / stockage) pointe une alloca morte → use-after-return — ce que
codegen ne peut vérifier, il fait confiance au stamp d'escape de sema.

Comptage : **2 S3**, **1 S4**, **1 note**.

---

## Findings

### [S3-001] closures/mod.rs:127-137 — `env_slot = f.params.len()` recalcule un compte que la déclaration ne partage pas
```rust
let env_slot = f.params.len() as u32;
// ...
let env_ptr = expect_ptr(
    llvm_fn.get_nth_param(env_slot).ok_or_else(...)?,
    "closure environment is the trailing pointer parameter",
)?;
```
L'ABI construit le pointeur de code en `ret (params…, ptr env)`
(`types_callable.rs:41-77`, `closure_code_fn_type` → `CallShape::Fat`),
donc l'env est le **dernier** paramètre. Le retour est toujours mappé par
valeur (`types_callable.rs:67-70`) : il n'existe pas de chemin `sret` en
codegen, l'index n'est donc pas décalé par un paramètre caché en tête.

Le compte, lui, n'est pas celui de la déclaration. `declare` construit la
signature sur `read::function::abi_params(f)` (`declare.rs:33`), qui
retire les paramètres de tête que l'ABI ne porte pas
(`SelfAbiKind::SynthesizedNotPassed`, `read/function.rs:36-40`) ;
`lower_env_capture` recalcule le slot depuis `f.params` (`:127`). Les deux
coïncident tant qu'aucune closure ne porte ce stamp — une hypothèse que
rien n'écrit ni ne vérifie, et dont la rupture donne
`get_nth_param(env_slot) == None` puis un `internal_err`.

**Pourquoi S3 :** aucune closure ne porte `SynthesizedNotPassed`
aujourd'hui, et l'échec serait une erreur typée, pas une corruption.

**Correction :** dériver le slot de l'env depuis la **signature LLVM
réelle** (`llvm_fn.count_params() - 1`, l'env étant par construction le
dernier) plutôt que du nombre de params HIR, ou stamper explicitement le
slot dans `closure_env` pour que codegen le lise au lieu de le recalculer.

---

### [S3-002] closures/mod.rs:48-56, 98-100 — un env **Stack** dont la valeur fat s'échappe → use-after-return
Le tier `Stack` alloue l'environnement dans la frame créatrice via
`build_entry_alloca` (`:51`), puis assemble la valeur fat
`{ code, env_ptr }` où `env_ptr` **pointe cette alloca** (`:98-100`). Si
cette valeur fat s'échappe de la frame (retournée, stockée dans un champ
qui survit, capturée par une closure de plus longue vie), l'appel ultérieur
via `lower_indirect_call` déréférencera un `env` **mort** (frame
dépilée) → use-after-return, lecture de captures corrompues.

Codegen **ne peut pas** détecter l'échappement ici — il transcrit le
`env_tier` stampé. Le contrat est donc entièrement sur l'analyse d'escape
de sema : `EnvTier::Stack` **doit** impliquer « la closure ne survit pas à
la frame créatrice ». Un mis-stamp (Stack pour une closure qui s'échappe)
est un UAF silencieux.

**Pourquoi S3 :** pas un bug de *ce* module (transcription correcte) —
c'est une dépendance critique à la justesse du stamp sema, à documenter
comme invariant d'entrée. Le `//!` du module mentionne « le tier de
stockage » stampé mais pas l'invariant de non-échappement qui rend Stack
sûr.

**Correction :** ajouter au `//!` l'invariant explicite (« `EnvTier::Stack`
⟹ closure non-échappante, garanti par l'escape analysis sema ») ; côté
sema, un `debug_assert` / invariant de test que toute closure marquée
Stack a un escape-state confiné. Cross-check avec la suite d'invariants
`crates/2-sema/axle_sema/tests/invariants.rs`.

---

### [S4-001] closures/mod.rs:60-96 — refcount inc **après** le store ; fenêtre de fuite si un store ultérieur throw
Dans la boucle de capture, pour un champ `Shared` co-possédé, l'inc de
refcount (`:75-95`) est émis **après** le `store` du champ (`:68`) et
**dans la même boucle** que les autres captures. Si une capture ultérieure
de la même boucle pouvait déclencher un unwind (elle ne le fait pas
aujourd'hui — `read_capture_source` ne fait que des loads locals/params,
non-throwing), l'environnement serait partiellement construit avec des
incs déjà émis mais pas encore appariés à un `DropClosureEnv` → fuite de
refcount. Aujourd'hui **inoffensif** (aucune capture ne throw), mais la
boucle mélange construction et gestion de refcount sans point de reprise.

**Pourquoi S4 :** pas de chemin throwing actuel dans la boucle ; note de
robustesse.

**Correction :** aucune action requise tant que `read_capture_source`
reste non-throwing ; si des captures évaluables (throwing) sont ajoutées
un jour, séparer la phase de store de la phase d'inc, ou envelopper d'un
cleanup partiel.

---

## Note

### N-1 — l'accord store/load repose entièrement sur l'ordre de `field_tys`
`lower_closure` dérive `field_tys` de `closure.captures` (`:44`) ;
`lower_env_capture` le dérive de `layout.field_tys` (`:128`). Les deux
**doivent** être dans le même ordre pour que `struct_gep(i)` désigne la
même capture des deux côtés. C'est garanti par sema (une seule source :
l'ensemble de captures ordonné), mais c'est un couplage implicite : un
réordonnancement de l'un sans l'autre corromprait chaque capture sans
diagnostic. À verrouiller par un test qui compile une closure multi-capture
de types hétérogènes et vérifie la valeur de chaque capture lue.

---

## Synthèse priorisée

| # | Sév | Lieu | Problème | Fix (résumé) |
|---|-----|------|----------|--------------|
| S3-001 | 🟡 S3 | closures/mod.rs:127 | `env_slot = f.params.len()` ≠ `abi_params(f).len()` de la déclaration | dériver de `count_params()-1` ou stamper le slot |
| S3-002 | 🟡 S3 | closures/mod.rs:51,98 | env Stack échappant → use-after-return | documenter/verrouiller l'invariant escape sema |
| S4-001 | 🔵 S4 | closures/mod.rs:75 | inc refcount après store, boucle mixte (fenêtre latente) | séparer store/inc si captures throwing ajoutées |
| N-1 | note | closures/mod.rs:44,128 | accord store/load = ordre de `field_tys` implicite | test multi-capture hétérogène |

**Verdict de la passe :** transcription **saine** (type d'env dérivé
identiquement, refcount apparié inc/dec lu sur `owned_fields`, tier
Shared refusé fort). `closure_code_fn_type` n'introduit aucun paramètre
LLVM en tête, l'index d'env porte donc sur la bonne position ; ce qui
reste est qu'il est recalculé au lieu d'être lu. Les trois points sont
des dépendances à la justesse des stamps sema (slot d'env, escape, ordre
des captures) à documenter comme invariants d'entrée.
