# Contrat sema↔codegen — Layout discriminant/tag d'enum + payload

**Date:** 2026-07-13
**Lens:** CONTRAT du tag d'enum et de son payload. Sema stampe deux faits
(la **backing** = largeur du tag, et le **discriminant** de chaque variant),
plus les types de champs déclarés par variant ; codegen transcrit à
l'écriture (`enum_ctor`) et à la lecture (`match_enum`). Angle neuf par
rapport à la fiche sprint-11 TYPE_LAYOUT (qui a validé la symétrie
écriture/lecture) : on regarde la **dualité tag-par-valeur / payload-par-index**
au sein d'un même stamp, le **bit-pattern des discriminants signés/négatifs**,
le **couplage d'alignement** de la ré-interprétation d'union, et la
**politique de largeur** du const-folding des discriminants explicites.

---

## Résumé

Le contrat est **sain et à source unique**, comme l'avait relevé la fiche
sprint-11. Les faits :

1. **Sema stampe, codegen transcrit.** `backing` (défaut `i32`,
   `enum_.rs:20,28,189-203`) et `discriminant` (explicite ou auto-incrément
   `saturating_add`, `enum_.rs:47,69,95`) vivent sur `HirEnumVariant`
   (`type_def.rs:164-172`). Codegen ne fait que `map(backing)` en type LLVM
   entier (`decl_types.rs:101`) et écrit/compare la valeur `discriminant`.
2. **La taille de l'union est calculée une seule fois, dans codegen** via
   `TargetData` (`decl_types.rs:105-124`, `union_storage`) — sema ne suppose
   jamais de taille (enum = type valeur, jamais routé en alloc).
3. **Payload adressé par `variant_index`, tag comparé par `discriminant`.**
   Les deux faits sont distincts et le couple est verrouillé par
   `test_enum_ctor_selects_layout_by_index_not_discriminant`
   (`enum_ctor.rs:239`, `disc=7/99`, `index=0/1`).
4. **Écriture et lecture partagent le même dériveur de layout de variant**
   (`variant_payload_struct`, `enum_layout.rs:35`) appelé et par `enum_ctor`
   (`:90`) et par `match_enum` (`:70`).
5. **Complétude gérée en amont.** Le jeu accepté s'est élargi depuis :
   `HirProgram::is_supported_enum_payload` accepte les quatre formes
   possédantes que `HirType::enum_payload_drop` classe — `string`, objet
   possédé, handle `Shared`/`Weak`, tableau dynamique — relâchées par le
   `DropEnumPayload` clé sur le tag. Restent dehors les `T[N]` statiques, les
   tuples, les vecteurs et les enums à payload. La porte a migré de `enum_.rs`
   vers `hir_checks/enum_payload.rs` ; discriminants dupliqués / hors-plage /
   non-const restent rejetés (`enum_.rs`).

Aucun **S1/S2**. Les findings sont trois **couplages implicites** vérifiés
sains mais non cross-checkés côté codegen (S3/S4), plus une **politique de
largeur documentée** (S4). Verdict **APPROVED**.

---

## Matrice de couverture

| Fait | Stampé (sema) | Écrit (codegen) | Lu (codegen) | État |
|---|---|---|---|---|
| `backing` (largeur tag) | `enum_.rs:189-203` → `type_def.rs:120` | `map(backing)` `decl_types.rs:101` | `tag.get_type()` `match_enum.rs:38` | ✅ 1 source |
| `discriminant` (valeur tag) | `enum_.rs:69,95` → `type_def.rs:171` | `const_int(disc as u64)` `enum_ctor.rs:77` | `const_int(disc as u64)` + `EQ` `match_enum.rs:38-41` | ✅ même expr des 2 côtés |
| `variant_index` (sélecteur payload) | nœud ctor `expr/mod.rs:139-140`, pattern `pattern.rs:87-88` | `variant_payload_struct(idx)` `enum_ctor.rs:90` | idem `match_enum.rs:70` | ✅ dériveur unique |
| types de champs par variant | `HirTypeDef::Enum.variants[i].fields` | GEP+store `enum_ctor.rs:91-96` | GEP+load `match_enum.rs:71-88` | ✅ `enum_layout.rs:46-50` |
| taille/align union | — (non supposée) | `abi_size/abi_alignment` `decl_types.rs:118-119` | même struct | ✅ TargetData, 1 calcul |
| body `{iN}` vs `{iN,[KxiA]}` | ordre déclaration | `decl_types.rs:102-124` | `unwrap_enum_tag` `enum_boundary.rs:27-40` | ✅ |

---

## Findings

> **Revérifié le 14 septembre 2026.** F2 change de forme : les deux côtés ne
> passent plus par la même porte (`const_exact` à l'écriture, `const_bits` à la
> lecture, `SignFill` différents), mais la conclusion tient et le kernel
> l'énonce (`builder/consts.rs` : « `value as u64` is the full two's-complement
> pattern »). Ce qui reste vivant de F2 est le commentaire de
> `stmt/drop_enum.rs`, qui affirme « sema assigns discriminants in
> `[0, 2^width)` » là où `enum_.rs` accepte une plage signée — `Red = -1` sur un
> backing `i32` passe.


### [S3] F1 — Dualité `variant_index` / `discriminant` : deux champs du même stamp, non cross-checkés en codegen

**Problème.** Le nœud pattern porte **deux** faits indépendants
(`pattern.rs:87-88`) : `discriminant` (comparé au tag,
`match_enum.rs:38-41`) et `variant_index` (sélecteur du layout de payload,
`match_enum.rs:70` → `variant_payload_struct`). Codegen les consomme
séparément sans vérifier qu'ils désignent **le même** variant.

**Pourquoi.** Si un stamp sema divergeait (le `discriminant` du variant A
mais le `variant_index` du variant B), codegen comparerait le tag contre A
et lirait le payload avec le struct de champs de B → **destructuration du
mauvais layout** (mauvais types de champs, potentiel mismatch de largeur au
load). Le risque est faible (les deux valeurs sont posées ensemble par le
même code de lowering du pattern, `pattern_lower.rs:266,294`), mais aucune
assertion côté codegen ne lie les deux. Le test verrouille `index ≠
discriminant` (bonne chose), pas leur **cohérence mutuelle**.

**Correction.** Optionnel : côté codegen, dériver `discriminant` depuis
`variants[variant_index].discriminant` plutôt que de le recevoir en
parallèle, pour n'avoir qu'une source. Ou une assertion debug liant les
deux. Priorité basse (drift intra-stamp).

**Réf.** `crates/axle_hir/src/pattern.rs:87-88` ;
`crates/axle_codegen/src/hir_codegen/expr/match_enum.rs:38-41,70`.

### [S4] F2 — Discriminant négatif sur backing signé : bit-pattern vérifié sain, non commenté

**Problème.** L'écriture (`enum_ctor.rs:77`) et la comparaison
(`match_enum.rs:38`) utilisent toutes deux
`const_int(discriminant as u64, false)` (sign_extend = false). Pour un
`discriminant` négatif (`Red = -1`) sur un backing `i32`,
`(-1_i64) as u64 = 0xFFFF…FFFF`, tronqué par `const_int` à la largeur du
tag → `0xFFFFFFFF`.

**Pourquoi.** Le résultat est **correct** parce que les deux côtés
produisent exactement le même bit-pattern tronqué : l'égalité `EQ` sur les
bits est valide indépendamment de la signedness. C'est un point **vérifié
sain**, pas un bug. L'invariant est écrit — mais à un seul endroit,
`aggregates/scoped_path.rs:35-37` — et ni `enum_ctor.rs:77` ni
`match_enum.rs:38` ne le portent, alors que ce sont eux qu'un refactor naïf
(ex. passer `sign_extend=true` d'un seul côté) casserait silencieusement. Un
**troisième** écrivain existe désormais, `stmt/drop_enum.rs:199`, dont le code
est symétrique donc correct, mais dont le commentaire (`:188-198`) affirme que
« sema assigne les discriminants dans `[0, 2^width)` » — ce qui est faux :
`enum_.rs:63` valide via `limits::fits` contre `limits::signed_range_of`
(`:171`), donc `Red = -1` sur `i32` est accepté.

**Correction.** Aucune action fonctionnelle. Éventuellement un commentaire
d'invariant sur `enum_ctor.rs:77` / `match_enum.rs:38` notant que la
symétrie du bit-pattern (même `const_int(_, false)` des deux côtés) est ce
qui rend l'égalité correcte pour un discriminant signé.

**Réf.** `crates/axle_codegen/src/hir_codegen/aggregates/enum_ctor.rs:77` ;
`crates/axle_codegen/src/hir_codegen/expr/match_enum.rs:38`.

### [S4] F3 — Ré-interprétation d'union : la sûreté d'alignement repose sur `max_align`, invariant implicite

**Problème.** `bind_enum_payload` GEP la storage `[K x iA]` (index 1) puis
la **ré-interprète** comme le struct de champs du variant (`variant_st`,
`match_enum.rs:67-80`). C'est sûr uniquement parce que la storage est
alignée sur `max_align = max(abi_alignment(variant_st))` sur *tous* les
variants (`decl_types.rs:107,119`) et que `iA` est l'entier de cette
alignement (`union_storage`, `decl_types.rs:135-140`). Donc l'alignement de
la storage domine celui de n'importe quel `variant_st`.

**Pourquoi.** L'invariant tient aujourd'hui (le `max` est pris sur tous les
variants). Mais la relation « alignement storage ≥ alignement de chaque
variant » est un **couplage implicite** entre deux fonctions
(`enum_body` calcule `max_align` ; `bind_enum_payload` fait le GEP
ré-interprété en supposant l'alignement suffisant). Un changement de
`union_storage` (ex. forcer `i8` pour compacter) casserait la sûreté du
load ré-interprété sans erreur visible.

**Correction.** Documenter le couplage (« la storage est alignée sur le max
des variants, donc tout `variant_st` GEP'd dessus est correctement aligné »)
en tête de `bind_enum_payload`. Aucune action code.

**Réf.** `crates/axle_codegen/src/hir_codegen/decl_types.rs:107,119,130-143` ;
`crates/axle_codegen/src/hir_codegen/expr/match_enum.rs:53-90`.

### [S4] F4 — Const-folding des discriminants explicites en i64, largeur backing non appliquée aux sous-termes

**Problème.** `eval_const_int` évalue **toute** l'expression du
discriminant en `i128` (`enum_.rs:222-244`, le fold entier tournant en `i128`
depuis `:47-48`), puis `enum_def` ne valide que la **valeur finale** contre la
largeur du backing (`limits::fits`, `enum_.rs:63`) avant de la rétrécir une
seule fois (`i64::try_from`, `:97`). Les sous-termes intermédiaires ne sont
**pas** réduits à la largeur du backing.

**Pourquoi.** C'est **délibéré et documenté** (`enum_.rs:207-221`) : le
discriminant *est* la constante gravée dans le tag, sans ré-évaluation
runtime, donc un enum à backing étroit dont un sous-terme déborde le backing
mais dont la valeur finale tient est accepté. Divergence
assumée vs la sémantique de wrap de `int_eval`. Pas un drift (aucun chemin
runtime ne ré-évalue). Noté pour complétude.

**Correction.** Aucune. Comportement voulu et commenté.

**Réf.** `crates/axle_sema/src/hir_builder/type_def/enum_.rs:236-282`.

---

## Canaux de drift

| Canal | Statut | Détail |
|---|---|---|
| Tag écriture vs lecture | **Sain** | `const_int(disc as u64, false)` identique (`enum_ctor.rs:77` / `match_enum.rs:38`) ; bit-pattern symétrique même pour disc signé (F2) |
| Layout payload écriture vs lecture | **Sain** | `variant_payload_struct(variant_index)` unique, appelé des 2 côtés (`enum_ctor.rs:90` / `match_enum.rs:70`) ; test `enum_ctor.rs:239` |
| Taille union (sema suppose ?) | **Sain** | Calculée 1× dans codegen via `TargetData` (`decl_types.rs:105-124`) ; sema ne suppose rien (enum = valeur) |
| `variant_index` ↔ `discriminant` cohérence | **Non cross-checké** (F1) | 2 champs du même stamp consommés séparément ; drift intra-stamp non détecté côté codegen |
| Alignement storage ↔ variant | **Couplage implicite** (F3) | Sûr car `max_align` domine ; relation non documentée entre `enum_body` et `bind_enum_payload` |
| Payloads non supportés | **Rejeté amont** | `is_supported_payload` (`enum_.rs:61-67,172-185`) rejette Shared/weak/array-dyn en sema → jamais en codegen |

---

## Synthèse priorisée

| Prio | ID | Sév. | Sujet | Action |
|---|---|---|---|---|
| 1 | F1 | S3 | `variant_index`/`discriminant` non cross-checkés en codegen | Dériver le disc depuis `variants[index]` OU assertion debug |
| 2 | F3 | S4 | Sûreté du load ré-interprété couplée à `max_align` (implicite) | Documenter le couplage en tête de `bind_enum_payload` |
| 3 | F2 | S4 | Bit-pattern disc signé sain mais non commenté | Commentaire d'invariant sur la symétrie `const_int(_, false)` |
| 4 | F4 | S4 | Const-fold i128, largeur backing non appliquée aux sous-termes | Aucune (délibéré, documenté) |

**Points sains à ne pas régresser :** source unique de taille d'union
(codegen/TargetData) ; dériveur de layout de variant partagé écriture/lecture ;
tag comparé par valeur / payload adressé par index verrouillés par test ;
payloads non supportés et discriminants invalides rejetés en sema avant
codegen.

**Verdict : APPROVED** (contrat à source unique, aucune re-dérivation ;
3 couplages implicites à documenter, 0 correction fonctionnelle requise).
