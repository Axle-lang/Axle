# Codegen bugs — Bornes de slice / sous-tableau

**Date:** 2026-07-13

**Lens:** Chasse ciblée sur le calcul de bornes des accès indexés et des
copies de sous-tableau : longueur retenue par la garde, offset d'en-tête,
compare signé/non-signé, et la copie `memcpy.inline` de tranche. Axle n'a
pas de type `slice` distinct — la « tranche » est l'accès `arr[i]` + la
copie inline d'un `[N x T]`. Lecture : `hir_codegen/mem/index/*`,
`mem/malloc_array.rs`, `optimization/intrinsics/memcpy_inline.rs`.
Consolidation seule, aucun code touché. `file:line` réels ; hypothèses
non tranchées marquées **(à confirmer)**.

Sprint-11 a déjà couvert ce chemin (`CODEGEN_MEM_INDEX_GEP_DEEP`,
`CODEGEN_ARRAY_ALLOC_FILL`) : drift `direct_array` (F-01), asymétrie
`static_buf_count` Local/Param (F-02), `.into_pointer_value()` à cru
(F-03), spill write-path (F-04), wrapper scalaire non gardé (F-06). On ne
les ré-instruit pas — on ajoute les trous **de borne** non encore relevés.

---

## Résumé

La garde de bornes `emit_bounds_trap` (gep.rs:272-290) est correcte dans
sa mécanique : un seul `icmp uge idx_i64, len` capte à la fois l'index
négatif (sext → énorme non-signé ≥ len) et l'index trop grand, et trappe
via `axle_panic_oob`. L'ordre garde-puis-GEP domine tout réemploi de CSE
(gep.rs:160-174) — vérifié sain.

Le vrai point faible est **la source de longueur** : pour un buffer
`malloc<T>(N)` à compte constant, la garde compare l'index à la **capacité
allouée** `static_buf_count` (gep.rs:165-169), jamais à une longueur
logique. Pour un `T[]` brut c'est correct (longueur ≡ capacité ≡ N), mais
la métadonnée `!invariant.load` posée sur la longueur dynamique
(gep.rs:257) **affirme que le tampon ne se redimensionne jamais** — un
invariant qui ne tient que pour un `malloc<T>(n)` brut, pas pour un backing
dont l'en-tête serait ré-écrit en place. La copie de tranche
(`emit_memcpy_inline`) délègue **entièrement** la non-superposition et la
borne à l'appelant, sans aucune assertion de repli.

Comptes : **0 S1**, **1 S2 (à confirmer)**, **4 S3**, **1 S4**.

---

## Findings

### [S2 — à confirmer] gep.rs:245-262 — `!invariant.load` sur la longueur dynamique = borne figée sur un tampon redimensionnable
`load_dynamic_array_len` charge la longueur au `ARRAY_LEN_OFFSET` puis
`invariant_md::attach_to_load_value` y accroche `!invariant.load`
(gep.rs:256-257). Cette métadonnée autorise LLVM à **hisser et CSE la
longueur hors de la boucle d'indexation** et à la traiter comme constante
pour toute la durée de vie du pointeur. La justification (gep.rs:240-244,
« a `malloc<T>(n)` buffer never resizes ») est vraie pour un `T[]` brut,
dont l'en-tête `[cap|len]` est écrit une fois par `write_array_header`
(malloc_array.rs:336-360) et jamais retouché.

Le danger : si un chemin quelconque ré-écrit `length` en place (une
collection stdlib qui bumperait la longueur de son backing `T[]` au lieu
de tenir un champ logique séparé), la garde de bornes lit alors une
**longueur périmée** — soit un OOB silencieux (longueur hissée trop
petite masque une trappe légitime → non, ça sur-trappe ; longueur hissée
trop grande → laisse passer un index hors zone écrite). L'`!invariant.load`
transforme une longueur mutable en promesse d'immutabilité que le
vérifieur LLVM ne peut pas contredire.

**FIX** : confirmer **(à confirmer)** qu'aucun `T[]` dont l'en-tête est lu
par cette garde n'a sa longueur ré-écrite après l'allocation (les
collections tiennent bien un champ `length` de classe distinct). Sinon,
retirer `!invariant.load` pour les backings mutables, ou stamper en sema
un bit `len_is_invariant` lu ici (CONV-001) plutôt qu'une politique
codegen inconditionnelle.

---

### [S3] gep.rs:164-169 — la garde `Checked` d'un buffer const compare à la CAPACITÉ, pas à une longueur logique
Pour un receveur porteur de `static_buf_count = N` (un `malloc<T>(N)` /
`T[N](v)` à N constant), `const_len` vaut `N` et la trappe compare
`idx >= N` (gep.rs:165-169). Un index dans `[0, N)` passe — y compris les
cellules **allouées mais jamais écrites** d'un buffer partiellement rempli.
Pour un tableau brut, l'index de tout `[0,N)` est légitime (mémoire zéro-
initialisée par `zero_data`), donc pas d'OOB mémoire ; mais si un backing
`static_buf_count` sert un jour de stockage à une collection dont la
longueur logique `L < N`, la garde autorise la lecture de `[L, N)` — des
slots null/zéro plutôt qu'une erreur de bornes logique attendue. Ce n'est
pas une corruption, c'est une **borne trop permissive** silencieuse.

**FIX** : garder la garde de capacité pour les tableaux nus (correct), et
router tout backing à longueur logique par le chemin dynamique
(`is_dynamic_array` → longueur d'en-tête) ou une longueur stampée.

### [S3] memcpy_inline.rs:46-56 — la copie de tranche ne vérifie ni superposition ni borne, sans repli
`emit_memcpy_inline` documente (lignes 47-49) que « the caller has already
verified `len <= MEMCPY_INLINE_MAX_BYTES` and that the dst / src buffers do
not overlap ». Aucun `debug_assert` ne matérialise ce contrat côté
émission : un appelant qui passerait deux tranches se recouvrant émettrait
un `@llvm.memcpy.inline` (non-`volatile`, superposition = UB par le
langref LLVM) sans garde. Le seul `debug_assert` présent porte sur la
disponibilité du kind d'attribut `align` (ligne 71), pas sur la sûreté de
la copie.

**FIX** : ajouter un `debug_assert!(len <= MEMCPY_INLINE_MAX_BYTES)` au
site d'émission et documenter/asserter la non-superposition à l'unique
appelant (le chemin de copie `[N x T]`), pour que la régression du calcul
de tranche casse en debug plutôt qu'en UB silencieux au runtime.

### [S3] malloc_array.rs:169-185 — `widen_count_to_i64` sext le compte, la garde de bornes zext l'index : deux conventions
Le compte d'allocation est **sign-extended** (`build_int_s_extend`,
malloc_array.rs:184) tandis que l'index de la garde de bornes est
zext/sext selon `idx_signedness` (gep.rs:79-100). Le compte a déjà passé
la garde `count >= 0` (malloc_array.rs:72-74, au *source width*), donc son
sext est sûr ; l'index est protégé par le compare non-signé. Les deux sont
corrects **isolément**, mais la longueur écrite dans l'en-tête (sext du
compte) et la longueur relue par la garde (zext implicite via le compare
UGE) reposent sur deux extensions opposées d'un même concept « nombre
d'éléments ». Même reproche que sprint-11 F-04 (fill vs alloc), ici entre
alloc et garde. Fragile si un jour un compte à bit de signe haut survit
à la garde.

**FIX** : dériver longueur-d'en-tête et longueur-de-garde du même helper
d'extension, ou documenter au site la dépendance à la garde `count >= 0`.

### [S3] gep.rs:169 — `const_int(n, false)` sur un `n : u64` non borné à i64
La longueur constante `n` (issue de `static_array_len` / `static_buf_count`,
gep.rs:165-167) est un `u64` injecté tel quel dans `const_int(n, false)`.
`array_total_bytes` protège l'*allocation* contre un `n` géant
(`checked_mul`/`checked_add`, malloc_array.rs:212-217) et `array_type`
refuse `n > u32::MAX` (gep.rs:194-195), mais la **garde de bornes** ne
partage pas ce garde-fou : un `n` construit hors de ces chemins serait
comparé tel quel. Latent (les comptes réels sont bornés bien avant), mais
la garde et l'allocation ne partagent pas la même borne supérieure.

**FIX** : router la longueur-de-garde par le même `u32::try_from` /
`checked_*` que l'allocation, ou asserter `n <= i64::MAX`.

### [S4] receiver.rs:145 — `HirExprKind::Deref` du write-path lower via `lower_ptr`, sans re-garde de bornes
`field_receiver_base_ptr` route `Deref(inner)` par `cg.lower_ptr(inner)`
(receiver.rs:145) : l'écriture `(*p).x = …` atterrit sur le pointeur
déréférencé sans repasser par une garde de bornes (il n'y a pas d'index).
Correct par construction (un deref n'est pas un accès indexé), noté pour
complétude : le seul chemin `Index` (receiver.rs:136-144) rappelle
`compute_index_gep` avec `i.check`, donc la garde de bornes du write-path
est bien préservée pour les écritures indexées.

---

## Canaux de drift

- **Longueur d'en-tête ⟷ garde de bornes** : `write_array_header` écrit
  `length = count` (malloc_array.rs:358-359) ; `load_dynamic_array_len`
  la relit (gep.rs:245-262). L'`!invariant.load` posé sur la relecture
  suppose l'immutabilité de l'écriture — deux sites, un invariant non
  matérialisé (S2).
- **Capacité vs longueur logique** : la garde const lit `static_buf_count`
  (capacité), la garde dynamique lit `length` (en-tête). Pour un `T[]`
  brut les deux coïncident ; pour tout backing à longueur logique séparée
  elles divergent (S3).

---

## Synthèse priorisée

| # | Sév | Lieu | Problème | Fix |
|---|-----|------|----------|-----|
| S2-001 | 🟠 (à confirmer) | gep.rs:256 | `!invariant.load` fige une longueur potentiellement mutable | confirmer immutabilité ou stamper `len_is_invariant` (CONV-001) |
| S3-001 | 🟡 | gep.rs:165-169 | garde const compare à la capacité, pas à une longueur logique | router tout backing logique par le chemin dynamique |
| S3-002 | 🟡 | memcpy_inline.rs:46 | copie de tranche sans assert borne/superposition | `debug_assert` len + doc non-superposition |
| S3-003 | 🟡 | malloc_array.rs:184 / gep.rs:79 | sext (compte) vs zext (index) sur le même « nb d'éléments » | helper d'extension partagé |
| S3-004 | 🟡 | gep.rs:169 | `n:u64` de garde non borné à i64, contrairement à l'alloc | partager le garde-fou `checked_*`/`try_from` |
| S4-001 | 🔵 | receiver.rs:145 | deref write-path sans garde (correct, noté) | aucun |

**Verdict de la passe : NEEDS WORK.** Aucun S1, un seul S2 conditionnel
(la métadonnée d'invariance de longueur), le reste étant des bornes
« trop permissives » ou des contrats de tranche non matérialisés. La
mécanique de la garde `arr[i]` reste saine ; le risque vit dans la
**source de longueur** (capacité vs logique, invariant.load) et dans
l'absence d'assertion au site de copie inline.
