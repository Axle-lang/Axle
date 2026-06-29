# Sema — Types, Bounds & Assignability Audit

**Date:** 2026-06-29
**Auditeur:** maintenance auditor (consolidation, read-only)
**Mode:** NO features / NO edits / NO Bash mutation / NO branch switch — Read + Write only.

## Scope

Tous les fichiers lus intégralement :

- `crates/axle_sema/src/hir_builder/types/` — `mod.rs` (430), `names.rs` (141), `named_refs.rs` (117), `tests.rs` (224)
- `crates/axle_sema/src/hir_builder/type_def/` — `class.rs` (368), `mod.rs` (263), `enum_.rs` (213), `trait_def.rs` (198), `layout.rs` (68), `struct_.rs` (59), `alias.rs` (19)
- `crates/axle_sema/src/hir_builder/bounds/` — `infer.rs` (423), `mod.rs` (404), `propagate.rs` (325)
- `crates/axle_sema/src/assignability/` — `mod.rs` (572), `rules.rs` (296)

Contexte vérifié en dépendance : `axle_hir::program::queries.rs` (`class_implements`,
`trait_chain_reaches`, `collect_trait_closure`), `axle_common::limits`,
`hir_builder/ctx/lower_ctx.rs` (`is_assignable_in` / `is_subclass_or_same`),
docs `sema/typing/{assignability,bounds-analysis}.md`.

---

## Résumé

| Sévérité | Compte | Nature |
|---|---|---|
| **S1** (crash / mémoire / miscompile) | **0** | — Aucun. Pas d'`unwrap`/`panic`/`Span::dummy`/`TypeId::new(0)` en production ; toute l'arithmétique d'inférence est `checked_*` ; toutes les récursions et walks terminent. |
| **S2** (logique / archi) | **1** | Narrowing entier implicite asymétrique en assignability (F1, à confirmer — contrat documenté). |
| **S3** (convention / dette / oversize) | **3** | Match non-exhaustif silencieux (F2), double évaluateur const-int (F3), trois walkers `AxleType` parallèles (F4). |
| **S4** (naming / idiome) | **6** | F5–F10 (collision de nom `bounds/`, conditions/arm mortes, commentaire faux, défensif inutile). |

**Verdict global : sain.** Le cœur typage est l'une des zones les mieux écrites du
dépôt : assignability **totale** (tout couple de types décidé), profondeur d'héritage
**centralisée** (`MAX_INHERITANCE_DEPTH`), inférence de range **terminante** et anti-overflow,
récursion d'assignability monomorphisée via shim `&dyn Fn`. **Aucun découpage de fichier
n'est requis** (voir §Fichiers — les comptes bruts incluent de gros modules de test).
Les trouvailles sont de la dette mineure et un point de sémantique à confirmer.

---

## Findings

### F1 — [S2] Assignability accepte le *narrowing* entier implicite, mais rejette le float→int (asymétrie) — `à confirmer`

`assignability/rules.rs:262-289` (`numeric_assignable`). Hors `VariableInit`, la règle
numérique est :

```rust
if from.is_float() && to.is_integer() { return false; }   // lossy → rejeté
match ctx { … _ => from.is_numeric() && to.is_numeric() }  // tout le reste accepté
```

Conséquence : en `CallArgument` / `Return` / `TernaryBranch` / `MatchArm`, un `i64` coule
silencieusement dans un slot `i32` (test `ternary_accepts_loose_numeric_either_direction`,
`mod.rs:382` le verrouille avec `I64 → I32`). Codegen tronquera la valeur. La doc
`AssignContext::CallArgument` parle de « Loose numeric↔numeric » et c'est le contrat
hérité de `hir_types_assignable` (CONV-034 le protège).

Le smell : la **même perte de données** est traitée différemment selon le type source —
`f64 → i32` est refusé comme lossy (commentaire explicite `rules.rs:266-274` : « the
explicit surface `as` rejects it »), alors que `i64 → i32` (tout aussi lossy, le `as`
le rejette aussi) est accepté. Un argument `g(longValue)` passé là où un `i32` est
attendu compile et tronque, sans diagnostic, là où `g(floatValue)` est rejeté.

**Recommandation :** confirmer que le narrowing int→int implicite est voulu hors
`VariableInit`. Si non, il devrait suivre la même logique que le garde float→int (refus
+ `implicit_*_forbidden`). À traiter via `.claude/roadmap/remaining.md` et un sample
`compile_fail` si la décision bascule (ne PAS modifier le contrat sans justification).

---

### F2 — [S3] `resolve_with_type_params` : `_ => None` masque une future variante `AxleType` porteuse de type-param

`types/mod.rs:147-181`. Le walker qui réécrit `Named{T}` en `HirType::TypeParam`
descend Pointer / Nullable / Range / Task / Future / Array puis termine sur `_ => None`.

C'est l'exact inverse de `named_refs::collect_named_refs` (`named_refs.rs:46-60`) qui
est **exhaustif par choix** avec un commentaire explicite : « Enumerated (no `_`) so a
new `AxleType` variant bearing a named sub-type breaks compilation here instead of being
silently skipped. »

Si une nouvelle variante `AxleType` portant un sous-type (p.ex. un futur composite)
est ajoutée, `resolve_with_type_params` la traitera comme une feuille → le `T` interne
ne sera jamais lowered en `TypeParam` → diagnostic « unknown type » trompeur sur du code
générique valide. Pas un crash, mais un trou silencieux que le compilateur ne signalera
pas au mainteneur. **Recommandation :** énumérer les variantes restantes (au moins les
composites non-walkés `Tuple` / `Function` / generic-class explicitement en `=> None`
avec le commentaire d'intention, et le reste des feuilles), pour aligner sur
`collect_named_refs`.

---

### F3 — [S3] Double évaluateur de constante entière (drift sema) — `enum_::eval_const_int` vs `int_eval::try_eval`

`type_def/enum_.rs:176-213` (`eval_const_int` + `apply_bin`) duplique la logique de
const-folding de `int_eval::try_eval`. Le commentaire l'assume (`enum_.rs:172-175` :
« Mirrors `int_eval::try_eval` but operates on the **AST** »), justifié car l'enum lowering
tourne avant que les expressions soient en HIR.

Risque de drift : les deux tables d'opérateurs doivent rester en lockstep. Un exemple
concret de divergence latente : `apply_bin` (`enum_.rs:209-210`) lowering `ShiftRight`
en `checked_shr` (arithmétique). Si `int_eval` ajoute/modifie une sémantique de shift
(logique `>>>`, masquage du compte de shift) sans toucher `apply_bin`, le discriminant
d'enum const-folderait différemment de la même expression en position non-enum, sans
qu'aucun watchdog ne le détecte. **Recommandation :** noter dans `remaining.md` la
contrainte de synchronisation, ou extraire la table d'opérateurs partagée (un trait
`ConstInt` paramétré sur AST/HIR) si l'effort le justifie.

---

### F4 — [S3] Trois walkers `AxleType` structurellement parallèles

Trois descentes manuelles sur l'arbre `AxleType` coexistent et doivent évoluer ensemble :

1. `named_refs::collect_named_refs` (`named_refs.rs:12-61`) — exhaustif.
2. `types::resolve_with_type_params` (`types/mod.rs:147-181`) — `_ => None` (cf. F2).
3. `ResolveCtx::resolve` (`types/mod.rs:252-333`) — exhaustif.

Chacun a un but distinct (collecte de noms / réécriture type-param / résolution finale),
donc une fusion n'est pas triviale ni forcément souhaitable. Mais leurs ensembles de
variantes wrapper traitées **divergent** (`resolve_with_type_params` ne descend ni `Tuple`
ni `Function`, documenté ; les deux autres si). C'est une surface de drift : ajouter
un wrapper oblige à se rappeler des trois sites, et seul (1) et (3) cassent à la
compilation. **Recommandation :** au minimum, documenter le trio dans un `//!` de
`types/mod.rs` listant les trois passes et leur portée respective, pour que le mainteneur
les trouve d'un coup.

---

### F5 — [S4] Le module `hir_builder/bounds/` n'a rien à voir avec les *generic bounds* — collision de nom

`bounds/mod.rs:1` se présente comme « Compile-time bounds inference for array index
access » : ce sont des bornes d'**intervalle entier** (`IntRange`) pour l'élision de
bounds-check, pas des **trait bounds** génériques. Or les *generic bounds* (E0601,
`class_param_bounds`, `stdlib_class/instantiate/bounds.rs`) sont un concept entièrement
distinct qui partage le mot « bounds ».

Un mainteneur cherchant « generic bound inference / soundness » (comme formulé dans le
cadrage de cet audit) atterrira à tort dans `hir_builder/bounds/`. **Recommandation :**
envisager `index_bounds/` ou `range_bounds/`, ou a minima une note croisée dans les
deux `//!` (« integer ranges, NOT trait bounds — see `instantiate/bounds.rs` for the
latter »). Note : la terminaison du *vrai* bound-check générique (`class_implements`,
profondeur cappée) a été vérifiée saine côté `axle_hir::program::queries`.

---

### F6 — [S4] Condition d'erreur OOB redondante — `lo >= n as i64` subsumée

`bounds/mod.rs:94` :

```rust
(Some(lo), Some(hi), Some(n)) if hi > n as i64 || lo >= n as i64 => { … OOB }
```

À ce point, la plage vide a déjà été collapsée en `unknown` (`mod.rs:85-88`), donc
`lo < hi`. Avec `hi <= n` (sinon le premier terme `hi > n` capte déjà), `lo < hi <= n`
⇒ `lo < n`, donc `lo >= n as i64` ne peut jamais être vrai sans que `hi > n` le soit
aussi. Le second terme est mort. Inoffensif mais trompeur. **Recommandation :**
supprimer `|| lo >= n as i64`.

---

### F7 — [S4] Arms numériques mortes en `VariableInit` — `(F32,F32) | (F64,F64)` couverts par `from == to`

`assignability/rules.rs:280-285` :

```rust
matches!((from, to),
    (HirType::F32, HirType::F64) | (HirType::F32, HirType::F32) | (HirType::F64, HirType::F64))
```

`is_assignable_dyn` court-circuite sur `from == to` en tête (`rules.rs:22-24`), donc les
deux paires identiques (`F32/F32`, `F64/F64`) sont inatteignables ici. Seule `F32 → F64`
est utile. **Recommandation :** réduire à `matches!((from, to), (F32, F64))`.

---

### F8 — [S4] Commentaire faux : « `checked_add` » alors que le code fait `saturating_add`

`type_def/enum_.rs:86-92`. Le commentaire dit « `checked_add` instead of `wrapping_add`
so a variant pinned at `i64::MAX` does not wrap », mais le code est :

```rust
next = discriminant.saturating_add(1);
```

La sémantique décrite (« hold at `i64::MAX` ») correspond à `saturating_add`, pas à
`checked_add` (qui renverrait `Option`). Le code est correct ; c'est le commentaire qui
nomme la mauvaise fonction (CONV-029 : le WHY est bon, le nom est faux). **Recommandation :**
remplacer « `checked_add` » par « `saturating_add` » dans le commentaire.

---

### F9 — [S4] `unwrap_or` défensif mort dans la règle de rank entier

`assignability/rules.rs:276-279` :

```rust
if from.is_integer() && to.is_integer() {
    return numeric_rank(from).unwrap_or(0) <= numeric_rank(to).unwrap_or(u8::MAX);
}
```

Le bras est gardé par `from.is_integer() && to.is_integer()`, et `numeric_rank` renvoie
toujours `Some` pour I8..I64. Les `unwrap_or(0)` / `unwrap_or(u8::MAX)` ne se déclenchent
jamais. Sans danger, mais le défensif suggère à tort qu'un entier peut manquer de rank.
**Recommandation :** soit l'assumer (`.expect("integer always ranks")` documenté
CONV-022), soit garder en l'état — purement cosmétique.

---

### F10 — [S4] Le bras OOB conserve l'ambiguïté `n as i64` que le bras `Elided` prétend éviter

`bounds/mod.rs:94` (erreur) utilise `hi > n as i64` tandis que le bras `Elided`
(`mod.rs:103`) compare dans le domaine non-signé `(hi as u64) <= n` *précisément* pour
éviter qu'une longueur `> i64::MAX` ne devienne négative (commentaire `mod.rs:98-102`).
Le bras d'erreur n'a pas reçu le même traitement : pour une longueur statique
`> i64::MAX`, `n as i64` devient négatif et `hi > négatif` est toujours vrai → faux
positif OOB. Purement théorique (un tableau inline de ~9 exaoctets est irréalisable),
mais l'asymétrie contredit le commentaire voisin. **Recommandation :** aligner le bras
d'erreur sur le domaine non-signé, ou ajuster le commentaire pour restreindre sa portée
au bras `Elided`.

---

## Doublons

| # | Sites | Nature | Verdict |
|---|---|---|---|
| D1 | `type_def/mod.rs:80-90` (`diagnose_duplicate_fields`, HashSet `seen`) vs `enum_.rs:32-39` (`seen_names`) | Même motif de dédup de noms, deux factories d'erreur distinctes (`duplicate_declaration` vs `duplicate_enum_variant`). Le `//!` de `diagnose_duplicate_fields` assume « Mirrors `enum_def`'s `seen_names` guard ». | Acceptable (messages distincts), mais un helper `first_duplicates(names) -> impl Iterator` partagé éliminerait le motif dupliqué. **S4.** |
| D2 | `enum_::eval_const_int`/`apply_bin` vs `int_eval::try_eval` | Évaluateur const-int AST vs HIR. | Voir **F3** — drift à surveiller. **S3.** |
| D3 | `collect_named_refs` / `resolve_with_type_params` / `ResolveCtx::resolve` | Trois walks `AxleType`. | Voir **F4** — portées divergentes. **S3.** |
| D4 | `class::prepend_base_fields` (`class.rs:110-124`) + `layout::flatten_inherited_layout` | Bien factorisé — `prepend_base_fields` délègue, aucune logique dupliquée. | **OK, pas un doublon.** |

---

## Fichiers trop longs / découpage

**Constat clé : AUCUN fichier du périmètre ne dépasse le cap de 450 lignes de *production*
(CONV-017).** Les comptes bruts cités dans le cadrage incluent de gros modules de test
inline, que le watchdog `check_file_lengths.sh` et CONV-017 excluent explicitement.

| Fichier | Lignes brutes | Début module test inline | **Lignes production** | Verdict |
|---|---|---|---|---|
| `assignability/mod.rs` | 572 | `mod promote_tests` ligne 221 | **~220** | OK — large (351 l. de tests). Pas de split. |
| `types/mod.rs` | 430 | `mod tests;` (externe) ligne 430 ; un `#[cfg(test)] use` ligne 30-31 ne compte PAS comme frontière (helper `test_boundary.sh`) | **~428** | OK mais le plus proche du cap. Candidat à un split *proactif* : extraire la synthèse stdlib paresseuse (`resolve_type` lignes 46-129) et/ou `resolve_with_type_params` dans un sous-module `types/resolve_scoped.rs`. Non urgent. |
| `bounds/infer.rs` | 423 | `mod tests` ligne 224 | **~223** | OK. |
| `bounds/mod.rs` | 404 | `mod tests` ligne 237 | **~236** | OK. |
| `bounds/propagate.rs` | 325 | `mod tests` ligne 138 | **~137** | OK. |
| `type_def/class.rs` | 368 | aucun (tout production) | **368** | OK, < 450. Cohésion correcte (lowering classe + héritage + table de méthodes). Si croissance future : extraire `lower_class_members` (lignes 145-248) dans `class/members.rs`. |
| `type_def/mod.rs` | 263 | `mod tests` ligne 92 | **~91** | OK. |
| autres | — | — | < 220 | OK. |

**Naming** : seul point relevé, F5 (`bounds/` vs generic bounds). Le reste suit la
taxonomie langage (CONV-018) : `type_def/{class,enum_,struct_,trait_def,alias}.rs`,
`assignability/{mod,rules}.rs`. `enum_.rs` documente le suffixe `_` (mot-clé Rust). Bon.

---

## Centralisation / SSOT

Globalement **exemplaire** — c'est un point fort de la zone :

| Donnée partagée | Home canonique | Consommateurs vérifiés | Verdict |
|---|---|---|---|
| Profondeur d'héritage | `axle_common::limits::MAX_INHERITANCE_DEPTH` (= 64) | `is_subclass_of` (`assignability/mod.rs:67`), `class_implements` (`queries.rs:272`), re-export `assignability::MAX_INHERITANCE_DEPTH` (`mod.rs:33`) | **Centralisé, une seule constante.** Aucune copie locale. |
| Walker class→trait/base | `axle_hir::program::class_implements` (slice-based) | re-exporté par `assignability` (`mod.rs:28`), wrappé par `LowerCtx::is_subclass_or_same` → `is_subclass_of` | **Source unique partagée** sema/HIR (commentaire `mod.rs:25-28`). |
| Terminaison closure de traits | `trait_chain_reaches` (visited-set) ⟂ `collect_trait_closure` (visited-set) | conformance + vtable build | **Aligné par construction** (`queries.rs:288-295` documente l'invariant anti-miscompile : les deux doivent s'accorder). |
| Rang numérique de promotion | `assignability::numeric_rank` | partagé avec `promote_numeric` + règle `VariableInit` (`mod.rs:171-175`) | **Une table de rangs.** |
| Profondeur d'instanciation générique | `axle_common::limits::MAX_INSTANTIATE_DEPTH` (= 64) | (hors périmètre strict, `instantiate/bounds.rs`) | Présent, cohérent avec MAX_INHERITANCE_DEPTH. |

Points mineurs :
- `DEFAULT_BACKING = HirType::I32` (`enum_.rs:20`) — `const` local, mais c'est un défaut
  propre à l'enum, sans autre consommateur → home correct, pas une violation SSOT.
- `numeric_rank` mappe I8..F64 → 1..6 en dur (`mod.rs:176-184`). C'est *la* définition de
  l'ordre, pas une copie. OK.

Aucun symbole ABI, label LLVM, ni seuil numérique hardcodé/dupliqué détecté dans le
périmètre.

---

## Synthèse priorisée

**À traiter (dette réelle, sans urgence) :**

1. **F1 / S2 — `à confirmer`** : trancher la sémantique du narrowing entier implicite
   (i64→i32 accepté en call/return/ternary/match, lossy comme float→int qui lui est
   refusé). Décision contractuelle → passer par `remaining.md` + sample si bascule.
   Ne PAS toucher le contrat sans justification (CONV-034).
2. **F2 / S3** : rendre `resolve_with_type_params` exhaustif (aligner sur
   `collect_named_refs`) pour fermer le trou silencieux sur future variante `AxleType`.
3. **F3 / S3** : verrouiller (note `remaining.md` ou extraction) la synchronisation des
   deux évaluateurs const-int (`enum_` vs `int_eval`).
4. **F4 / S3** : documenter le trio de walkers `AxleType` dans le `//!` de `types/mod.rs`.

**Nettoyage cosmétique (lot unique, faible risque) :**

5. F6 (condition OOB morte `lo >= n`), F7 (arms `F32/F32`,`F64/F64` mortes), F8
   (commentaire `checked_add`→`saturating_add`), F9 (`unwrap_or` défensif), F10 (domaine
   non-signé dans le bras d'erreur OOB), F5 (note de nom `bounds/`).

**À ne PAS faire :**

- Aucun découpage de fichier n'est requis (tous < 450 l. production). `types/mod.rs`
  (~428 prod.) est le seul candidat à un split *proactif*, optionnel.
- Ne pas « unifier » les trois walkers `AxleType` en un seul — leurs buts diffèrent ;
  documenter suffit.
- Ne pas modifier les samples `tests/samples/*` ni `invariants.rs` (contrat exécutable).

**Conclusion** : zone saine, défensivement écrite, SSOT respectée, terminaison prouvée
partout. Zéro S1. La seule décision de fond est F1 (asymétrie de narrowing) ; le reste
est de la finition.
</content>
</invoke>
