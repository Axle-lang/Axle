# Contrat sema↔codegen — Drop & Refcount

**Date:** 2026-06-29

**Lens:** CONTRACT pour l'émission DROP / REFCOUNT. `drop_insertion` (sema) insère
des *statements* de drop explicites et `refcount_balance` insère des inc/dec ;
codegen abaisse ces nœuds HIR vers des appels runtime. On audite que **chaque
node-kind drop/refcount que sema peut émettre est abaissé par codegen** (aucun
variant silencieusement ignoré), que **l'ordre est préservé**, et que codegen
**ne re-dérive jamais** une décision de drop (CONV-001). Garantie exactly-once
sur chaque arête de control-flow telle qu'abaissée.

---

## Résumé

Le contrat est **globalement honoré** : tout node-kind drop/refcount que les
passes sema peuvent produire possède un abaisseur codegen atteint par un
dispatcher **exhaustif sans `_`** (CONV-003), et l'ordre d'émission (inc avant
dec, decs avant le terminateur) est préservé verbatim par codegen. Aucun S1
(double-free / leak / UAF) n'a été trouvé sur le chemin abaissé : la sûreté
repose sur deux invariants tenus aujourd'hui — (a) `refcount_balance` (incs)
**précède obligatoirement** `drop_insertion` (decs) via la dépendance
`CheckId::DropInsertion.requires() == [RefcountBalance]` ; (b) les deux mécanismes
de cleanup (decs émis-en-HIR par sema vs balayages de sortie côté codegen :
chaînes FFI, defers, finally, synchronized) ciblent des **ensembles de ressources
disjoints**.

Trois zones de fragilité contractuelle ressortent, toutes non-fatales
aujourd'hui mais latentes :

1. **F1 (S2, contract-hole) — `DropEnumPayload` : critère « champ owning »
   dupliqué ET re-dérivé en codegen.** Sema (`collect_owning_enums`) décide
   *quels enums* reçoivent le statement (String only) ; codegen
   (`collect_owning_variants`) re-dérive *quels champs* sont owning en marchant
   la **définition de type** — c'est exactement le motif CONV-001 (codegen
   re-dérive un fait que sema connaît), appliqué à un `TypeDef` au lieu d'un
   `HirExpr`. Divergence future ⇒ leak silencieux.
2. **F2 (S3, doc-drift) — `cleanup.rs` ment sur ses producteurs.** Le doc-comment
   affirme que `drop_insertion` *stamp* `StringFree` / `MutexDestroy` / `StackDtor` ;
   en réalité seul `StackDtor` est produit. `StringFree` / `MutexDestroy` ne sont
   construits par **aucune** passe sema (variantes mortes côté émission).
3. **F3 (S3) — ordre LIFO non-global entre mécanismes.** Les decs sema (avant
   `Return`) s'exécutent avant les balayages codegen ; le LIFO source-global
   n'est pas garanti entre les deux familles (sans danger mémoire car disjoint).

**Verdict : APPROVED (contrat tenu) — 0 S1, 1 S2, 2 S3, 1 S4.**

---

## Matrice de couverture

Node-kind émis par sema (drop/refcount) → producteur sema → abaisseur codegen →
symbole runtime.

| Node-kind HIR | Producteur(s) sema (drop/refcount) | Dispatcher codegen | Abaisseur | Symbole runtime |
|---|---|---|---|---|
| `HirExprKind::RefcountInc { class_id, inner }` | `refcount_balance` (alias `let q=p`, réassign), `synth_dtor`, `pointer_ops` (user), `body_subst`/`body_remap` (stdlib) | `expr/dispatcher.rs:101` | `alloc/refcount.rs::refcount_inc` | `REFCOUNT_INCREMENT` |
| `HirExprKind::RefcountDec { class_id, inner }` | `drop_insertion::emit_dec` (fallthrough Shared), `refcount_balance` (réassign dec ancien référent), `synth_dtor` | `expr/dispatcher.rs:104` | `alloc/refcount.rs::refcount_dec` → `emit_dec_with_drop` | `REFCOUNT_DECREMENT` + `SHARED_FREE` (+ `__dtor`) |
| `HirExprKind::WeakDec(inner)` | `drop_insertion::emit_dec` (HeapWeak), `synth_dtor` (champ weak) | `expr/dispatcher.rs:113` | `alloc/transitions.rs::emit_weak_dec` | `WEAK_DECREMENT` |
| `HirStmtKind::FreeArray { ptr, element_cleanup }` | `drop_insertion::emit_dec` (T[] dynamique), `synth_dtor` (champ T[]) | `stmt/dispatcher.rs:85` | `alloc/array_free.rs::lower_free_array` | per-slot (`REFCOUNT_DECREMENT`/`SHARED_FREE`/`__dtor`) + `FREE` |
| `HirStmtKind::DropArray { ptr, has_header, free_size }` | `drop_insertion::register_owned_object_cleanup` (buffer `T[N](v)`/`malloc<T>`) | `stmt/dispatcher.rs:97` | `alloc/free.rs::lower_drop_array` | `FREE` (libc) ou `HUGE_FREE` (mmap) |
| `HirStmtKind::DropOwnedObject { class_id, ptr, nullable }` | `drop_insertion` (try_unwrap recovery, call-fresh-owned), `synth_dtor` (champ HeapOwned) | `stmt/dispatcher.rs:92` | `alloc/free.rs::lower_drop_owned_object` → `array_free::emit_dtor_then_free` | `__dtor` (opt) + `FREE` |
| `HirStmtKind::StackDtor { class, ptr }` | `drop_insertion` (StackAlloc d'une classe à dtor) | `stmt/dispatcher.rs:91` | `stmt/cleanup.rs::lower_stack_dtor` | `<class>::__dtor` (pas de free) |
| `HirStmtKind::DropEnumPayload { local, enum_ty }` | `drop_insertion::emit_dec` (enum owning-payload) | `stmt/dispatcher.rs:102` | `stmt/drop_enum.rs::lower_drop_enum_payload` | `STRING_FREE` par champ String actif |
| `HirStmtKind::Free(e)` (user `free()`) | lowering user (hors passes drop) | `stmt/dispatcher.rs:84` | `alloc/free.rs::lower_free` | `FREE` |
| `HirStmtKind::StringFree(e)` | **AUCUN producteur sema** (variante morte côté émission) | `stmt/dispatcher.rs:89` | `stmt/cleanup.rs::lower_string_free` | `STRING_FREE` |
| `HirStmtKind::MutexDestroy(e)` | **AUCUN producteur sema** | `stmt/dispatcher.rs:90` | `stmt/cleanup.rs::lower_mutex_destroy` | `MUTEX_DESTROY` |

**Mécanisme parallèle (cleanup piloté par codegen, hors nœuds-HIR drop) — pour
mémoire :**

| Ressource | Fait stampé par sema | Émission codegen | Symbole |
|---|---|---|---|
| `AxleString` FFI possédée | `HirLocal.owns_ffi_string` (`ffi_string_ownership.rs`) | `ctx/cleanup_chain.rs::emit_owned_ffi_string_frees*` (balayage de sortie, slot nullé après free) | `STRING_FREE` |
| Mutex `synchronized` | structure `HirSynchronizedStmt` | `cleanup_stack` / `emit_pending_cleanups` | `MUTEX_DESTROY` (via `cleanup::emit_cleanup`) |
| `defer { … }` | structure `HirStmtKind::Defer` | `flush_pending_defers*` (LIFO) | (corps re-abaissé) |
| `finally` | `HirTryCatchStmt.finally_block` | `emit_finallies_above_depth` | (corps re-abaissé) |

**Couverture exhaustivité :** `stmt/dispatcher.rs` (45-156) et `expr/dispatcher.rs`
ne portent **aucun bras `_`** — un nouveau `HirStmtKind`/`HirExprKind` casse la
compilation codegen (CONV-003). Les marcheurs sema qui ré-énumèrent ces kinds
(`self_tail_call/{mod,rewrite}.rs`, `loop_unroll/*`, `tail_call.rs`,
`loop_shape.rs`, `body_remap.rs`, `body_subst.rs`) les listent **exhaustivement
sans wildcard** (gate `check_no_hir_stmt_walk_wildcard.sh`). **Aucun variant
silencieusement ignoré.**

---

## Findings

### F1 — `DropEnumPayload` : critère « champ owning » re-dérivé en codegen (S2, contract-hole / CONV-001)

- **Sema décide *quel enum*** reçoit un `DropEnumPayload` :
  `drop_insertion/collectors.rs:30-45` (`collect_owning_enums`) filtre les enums
  dont au moins un variant a un champ `matches!(t, HirType::String)`.
- **Codegen re-dérive *quels champs*** sont owning :
  `stmt/drop_enum.rs:127-154` (`collect_owning_variants`) marche
  `cg.hir.type_def(enum_ty)` et refiltre `matches!(t, HirType::String)` pour
  calculer les indices de champs à libérer.

Le critère « champ owning d'un enum » existe donc **en double**, et codegen le
calcule à partir de la **définition de type HIR** — précisément le motif que
CONV-001 interdit (« codegen re-dérive un fait que sema connaît »), ici sur un
`TypeDef` plutôt qu'un `HirExpr` (d'où l'absence de déclenchement des watchdogs
`check_no_hir_walker_in_codegen.sh`, calibrés sur `&HirExpr`).

**Risque latent (non déclenché aujourd'hui) :** si la notion « owning payload »
s'élargit côté sema (ex. un variant portant `Shared<U>`, un `T[]`, un
`HeapOwned`) sans mise à jour conjointe de `collect_owning_variants`, alors sema
**émet** le `DropEnumPayload` (l'enum est flaggé owning) mais codegen **ne libère
rien** pour le champ non-String (`owning_idx` vide pour ce variant) → **leak
silencieux** d'un `Shared`/buffer/objet enfoui dans le payload. Inversement, un
élargissement côté codegen seul libérerait un champ que sema n'attend pas → free
sur une valeur jamais inc'ée (double-free) — bien que la symétrie actuelle
String-only rende les deux côtés cohérents.

- **FIX (contrat) :** stamper la liste des `(variant_disc, owning_field_indices)`
  sur le `HirTypeDef::Enum` (ou un side-table `hir_analyses`) au moment où
  `collect_owning_enums` calcule déjà le verdict, et faire lire à
  `collect_owning_variants` cette liste stampée au lieu de re-marcher les champs.
  Un seul critère, une seule définition de « champ owning ». À défaut a minima,
  extraire le prédicat partagé (`fn enum_field_is_owning(&HirType) -> bool`) dans
  `axle_hir` (L1), façon `ArrayElementCleanup::classify`, pour que les deux côtés
  consomment **le même** classifieur SSOT.

### F2 — `cleanup.rs` : doc-comment faux sur les producteurs (S3, CONV-031/035)

`crates/axle_codegen/src/hir_codegen/stmt/cleanup.rs:3-9` affirme :

> « The compiler-inserted teardown statements `drop_insertion` stamps on the HIR
> (`StringFree`, `MutexDestroy`, `StackDtor`) … »

C'est faux : `drop_insertion` ne produit que `StackDtor` (`emit_dec.rs:66-83`).
Vérification grep (constructeurs, hors bras de `match`/dump/définition HIR) :
`StringFree(` et `MutexDestroy(` n'ont **aucun site de construction** en sema —
ce sont des variantes **mortes côté émission**. Le free réel des `AxleString`
possédées passe par le balayage codegen `owned_ffi_strings` (piloté par le flag
`HirLocal.owns_ffi_string`, stampé par `hir_analyses::ffi_string_ownership`), et
la destruction mutex par le `cleanup_stack` du lowering `synchronized` — aucun
des deux ne transite par un nœud HIR `StringFree`/`MutexDestroy`.

- **FIX :** corriger le `//!` pour décrire l'état présent (« `StackDtor` est
  stampé par `drop_insertion` ; `StringFree`/`MutexDestroy` sont des points
  d'abaissement disponibles mais non émis par les passes drop — l'ownership des
  AxleString et la destruction mutex sont pilotées par les balayages de sortie
  côté codegen »). Décider si les deux variantes + abaisseurs doivent être
  conservés (point d'extension) ou retirés (code mort) — à trancher hors de cet
  audit (`@architect`). (à confirmer : aucun producteur dans un chemin stdlib /
  proc-macro non couvert par le grep.)

### F3 — Ordre LIFO non-global entre mécanismes de cleanup (S3)

Sur une arête `Return`, `handle_return` (`handle_stmt.rs:308-360`) pousse les decs
sema **avant** le `HirStmtKind::Return` ; codegen les abaisse en ordre, puis
`lower_return` lance les balayages codegen (defers, ffi-strings, finally,
synchronized). Conséquence : l'ordre global de destruction est
`[decs sema, LIFO interne] → [balayages codegen, LIFO interne]`, **pas** un LIFO
source-global unique. Un `Shared<T>` déclaré *avant* une `AxleString` possédée
sera décrémenté **avant** que la string (déclarée plus tard) soit libérée —
l'inverse du LIFO source.

Sans danger mémoire : les ensembles de ressources sont **disjoints** (cf. Canaux
de drift §C2), donc aucun dtor n'observe l'autre ressource déjà libérée. Impact
seulement si un `~T()` a un effet de bord dont l'ordre relatif à une libération
de string compte — non observable dans le modèle actuel.

- **FIX :** documenter explicitement l'ordre inter-mécanismes comme partie du
  contrat (un `//!` dans `cleanup_chain.rs` ou `destructors.md`), ou — si un LIFO
  source-strict devient requis — unifier les deux familles derrière une seule
  pile de cleanup ordonnée. Pas d'action de sûreté requise aujourd'hui.

### F4 — `DropEnumPayload` : discriminant `as u64` (S4, idiom — déjà documenté)

`drop_enum.rs:116` construit la case du switch via
`tag_ty.const_int(*disc as u64, false)`. L'invariant (disc non-négatif, dans
`[0, 2^width)`, écrit identiquement par `aggregates::enum_ctor` et lu par
`expr::match_enum`) est explicité en commentaire (lignes 105-115). Pas de
re-dérivation : le tag est lu, pas recalculé. Conforme. Aucune action.

---

## Canaux de drift

- **C1 — Critère « owning » dupliqué (enum).** Voir F1. `collect_owning_enums`
  (sema) ⟷ `collect_owning_variants` (codegen), tous deux hard-codent
  `HirType::String`. Pas de SSOT partagé → drift possible. **Le plus sérieux.**

- **C2 — Disjonction des ensembles de ressources (invariant de sûreté
  load-bearing).** L'absence de double-free dépend de ce que `drop_insertion`
  **ne registre jamais** un local de type `HirType::String` nu (vérifié :
  `emit_dec.rs` n'a aucun bras `String` ; le seul `HirType::String` du module est
  dans le filtre enum-payload et un test). Les strings FFI sont exclusivement
  gérées par le balayage codegen `owned_ffi_strings`. Si un jour `drop_insertion`
  émettait un `StringFree`/`RefcountDec` sur un local déjà couvert par le
  balayage codegen, ce serait un **double-free immédiat (S1)**. À protéger par un
  test/invariant explicite.

- **C3 — Ordre des passes inc/dec.** `refcount_balance` doit précéder
  `drop_insertion`. Aujourd'hui garanti par `DropInsertion.requires() ==
  [RefcountBalance]` (`checks_run.rs:115-117`) + `RefcountBalance.requires() ==
  [Ownership]`. Si le graphe de dépendances des `HirCheck` était réordonné, les
  decs tomberaient sur des counts jamais incrémentés → double-free. Verrou
  structurel correct, mais implicite (pas de test direct sur l'ordre relatif).

- **C4 — Symétrie inc/dec (le set partagé).** `is_inc_balanced_shared`
  (`refcount_balance.rs:75`) DOIT rester exactement égal au sous-ensemble
  strong-refcount de `drop_insertion` (`is_strong_shared`, `handle_stmt.rs:156`).
  Les deux sont des `matches!` séparés sur `HeapShared` / `Nullable<HeapShared>`.
  Drift = soit un alias inc'é jamais dec'é (leak), soit dec'é jamais inc'é
  (double-free). Couvert par tests (`test_balance_*`), mais critère **dupliqué**
  (pas un prédicat partagé) — canal de drift à surveiller.

- **C5 — Re-abaissement sur l'arête d'unwind.** `call_site_unwind_cleanups`
  (snapshots `HirStmt` posés par `stamp_throwing_calls`) sont re-abaissés via
  **le même** `stmt::dispatcher::lower` (`post_call_check.rs:185`). Bon : pas de
  chemin d'abaissement parallèle, donc pas de drift entre arête normale et arête
  unwind. La sûreté anti-double-free repose sur le fait que l'arête unwind
  **sort** de la frame (les decs du chemin normal ne sont jamais atteints) —
  argument documenté, correct.

- **C6 — Classifieur per-slot `ArrayElementCleanup::classify` (positif).**
  `FreeArray.element_cleanup` est un enum L1 (`axle_hir/src/stmt/mod.rs:42`)
  calculé par **un seul** classifieur partagé `drop_insertion` ⟷ `synth_dtor`,
  et codegen `lower_free_array` matche ses 3 variants **exhaustivement**. C'est le
  modèle correct que F1 devrait suivre. Aucun drift.

---

## Synthèse priorisée

| # | Sév. | Emplacement | Problème | Fix |
|---|---|---|---|---|
| F1 | **S2** | `drop_enum.rs:127-154` ⟷ `collectors.rs:30-45` | Critère « champ owning » d'enum dupliqué ET re-dérivé en codegen depuis le `TypeDef` (motif CONV-001 hors portée des watchdogs `&HirExpr`) ; élargissement futur ⇒ leak silencieux | Stamper la liste des champs owning par variant (sema), ou extraire un prédicat SSOT en L1 façon `ArrayElementCleanup::classify` |
| F2 | S3 | `stmt/cleanup.rs:3-9` | Doc affirme que `drop_insertion` stamp `StringFree`/`MutexDestroy` — faux, aucun producteur sema (variantes mortes côté émission) | Corriger le `//!` ; trancher rétention vs suppression des variantes/abaisseurs (`@architect`) |
| F3 | S3 | `handle_stmt.rs:308-360` + `cleanup_chain.rs` | LIFO inter-mécanismes non garanti (decs sema avant balayages codegen) ; sûr car ressources disjointes | Documenter l'ordre comme contrat, ou unifier les piles si LIFO strict requis |
| C2 | (S1 latent) | `drop_insertion/emit_dec.rs` | Disjonction strings-FFI ⟷ decs sema : invariant de sûreté implicite | Test/invariant : `drop_insertion` ne registre jamais un local `owns_ffi_string` |
| F4 | S4 | `drop_enum.rs:116` | `disc as u64` — invariant documenté, conforme | Aucune |

**Verdict : APPROVED.** Le contrat sema↔codegen drop/refcount est tenu : couverture
complète des node-kinds, dispatchers exhaustifs, ordre inc→dec et decs→terminateur
préservés, arête unwind ré-abaissée par le même dispatcher. Aucun double-free /
leak / UAF actif. Le seul point bloquant pour la robustesse long-terme est **F1**
(re-dérivation du critère owning-enum) ; les autres sont du durcissement de doc et
d'invariant.
