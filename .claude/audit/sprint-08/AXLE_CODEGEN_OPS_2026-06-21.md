# Audit consolidation — `axle_codegen::hir_codegen::ops`

**Thématique** : lowering des opérateurs arithmétiques / binaires / comparaison —
signedness (`sdiv`/`srem`/`ashr` signés), garde de division (zéro et `INT_MIN / -1`),
réconciliation de largeurs LLVM, peephole `!bool[i]`, cache CSE entier par bloc,
chemin vectoriel SIMD.

**Périmètre** :
`crates/axle_codegen/src/hir_codegen/ops/{mod.rs, arith.rs, cmp.rs, vector_div_guard.rs, tests.rs}`
(1215 lignes au total, le plus gros fichier `arith.rs` à 364 lignes — tous sous le cap CONV-017).

**Sévérité dominante** : S2 (un crash latent de codegen sur l'affectation composée vectorielle,
dont le correctif passe par le dispatcher d'`ops`) + une lacune de tests notable.

**Risque de régression du correctif** : faible. Les findings S1/S2 sont des cas
non couverts (vecteur composé, char) qui ne touchent pas les chemins verts existants ;
les durcissements proposés sont ajoutifs.

---

## Constat de santé (ce qui est SAIN — à ne pas « corriger »)

Avant les findings, je calibre : le cœur de ce module est **solide et correct**.
Détruire ces invariants serait une régression.

1. **Signedness scalaire = toujours signé** : `arith_int` câble `signed=true`
   (`arith.rs:206`) et `bit::Shr` câble `ashr` (`mod.rs:79`). Ce n'est PAS un fait
   re-dérivé en violation de CONV-001 : Axle n'a **aucun type scalaire non signé**
   (`axle_hir/src/ty/mod.rs:129` « Axle has no unsigned scalar »). Le seul axe
   signé/non signé réel — les voies vectorielles — est bien lu du champ stampé
   `HirType::Vec { signed }` (`arith.rs:44`, propagé dans `build_int_op`/`emit_vector_div_guard`).
   Le contrat « sema décide » est respecté.

2. **Garde de division** : les deux UB de `sdiv`/`srem` (diviseur nul ET `INT_MIN / -1`)
   sont gardées exactement une fois (`emit_signed_div_guard`, `arith.rs:254`), le float
   garde le diviseur nul via `OEQ` qui laisse passer `NaN` à dessein (`arith.rs:342`),
   et le vecteur relève les mêmes gardes lane-wise en distinguant correctement
   `signed=false` (zéro seul, pas d'overflow `INT_MIN/-1` car non-UB pour `udiv`,
   `vector_div_guard.rs:46`). Le `is_const_signed_div_safe` (`arith.rs:221`) élide la
   garde uniquement quand les deux UB sont prouvablement impossibles, avec un
   `_ => return false` conservateur sur les largeurs non standard — choix sûr.

3. **Sûreté du cache CSE entier** : `arith_cache` est purgé à chaque changement de bloc
   via le sentinelle `load_cache_block` (`cache_api.rs:35`) routé par le
   `BlockCacheRegistry` exhaustif (`block_caches.rs:43`), avec un test d'intégration
   qui épingle l'invariant. La garde de division qui scinde le bloc déclenche une
   rotation au moment du `record_arith` suivant, donc une valeur SSA mise en cache
   ne peut jamais être réutilisée dans un bloc qu'elle ne domine pas. **Pas de
   miscompile de domination.** La clé inclut le tag d'opérateur via `discriminant`
   et préserve l'ordre lhs/rhs (correct pour `sub`/`div`/`mod` non commutatifs).

4. **Peephole `!bool[i]` et erase** : l'effacement du `trunc i8→i1` mort est gardé par
   `get_first_use().is_none()` (`mod.rs:205`) ET la valeur tronquée n'est mise en cache
   nulle part (le store-forwarding ne garde que le `i8` brut, `mem/index/read.rs:56`,
   et `narrow_to_hir` ne cache rien). **Pas de use-after-erase.** Bon réflexe mémoire.

5. **Réconciliation de largeurs bitwise** : `sext` pour `and`/`or`/`xor` préserve tous
   les patterns de bits sur les valeurs signées (le seul type entier d'Axle),
   `zext`/`trunc` pour le compte de shift — correct, et la justification round-trip
   bitcode est exacte.

6. **Aucun membre de la famille panic en production** : zéro `unwrap`/`expect`/`panic!`/
   `unreachable!`/`Span::dummy()` hors `tests.rs`. Les chemins « ne peut pas arriver »
   (ordering sur pointeur/string) remontent un `internal_err` typé (`cmp.rs:140,196`).
   Les `//!` de module sont présents et précis sur les invariants.

---

## Findings

### Finding 1 — Affectation composée sur vecteur SIMD : crash de codegen (`v += w`)

**Le fait.**
Le chemin de lowering de `CompoundOp::Arith` (l'affectation composée `v += w`,
`v /= w`, …) est `assignment::apply_arith_op`, qui dispatche ainsi
(`assignment/assign.rs:235`) :

```rust
let lhs = coerce_numeric(cg, lhs, result_ty)?;   // Vec → passe inchangé (_ => Ok(v))
let rhs = coerce_numeric(cg, rhs, result_ty)?;
if result_ty.is_float() { … into_float_value() … }
else {
    let l = lhs.into_int_value();   // ⚠ VectorValue → panique inkwell
    let r = rhs.into_int_value();
    let out = crate::hir_codegen::ops::arith_int(cg, op, l, r)?;
    …
}
```

`HirType::Vec` n'est ni `is_float()` (`classify.rs:15`) ni `is_integer()`, donc une
affectation composée à un vecteur prend la branche `else` et appelle `.into_int_value()`
sur une `VectorValue` — ce qui panique à l'intérieur d'inkwell.

Ce chemin est **atteignable** : sema accepte l'arithmétique vectorielle binaire
`v + w` (`hir_builder/expr/binary/arith.rs:47-64`, formes vectorielles explicitement
typées) et `promote_numeric` renvoie le type `Vec` (`assignability/mod.rs:239`).
La garde de l'affectation composée (`hir_builder/expr/assignment.rs:122`) ne vérifie
QUE `is_assignable(rhs, lv)` — `i32x4` est assignable à `i32x4` — sans exiger un
scalaire. Donc `v += w` passe sema puis crashe au codegen.

Le chemin scalaire/vectoriel correct existe déjà : `ops::arith` (le dispatcher,
`arith.rs:31`) teste `if let HirType::Vec { signed, .. } = result_ty` en premier et
route vers `arith_vector`, qui applique la garde de division lane-wise et la bonne
signedness. `apply_arith_op` court-circuite ce dispatcher et perd les deux.

**Pourquoi c'est un risque ou un bug.**
Crash du compilateur (panique inkwell) sur un programme utilisateur valide — donc
violation directe de « le compilateur retourne ses erreurs en données, jamais de
panique » (CONV-021/023), et au-delà du finding : l'affectation composée vectorielle,
si on la « réparait » par un simple `into_vector_value`, contournerait quand même la
**garde de division vectorielle** (`v /= w` produirait du poison sur une lane à
diviseur nul au lieu d'aborter) — exactement la corruption silencieuse que la garde
d'`ops` existe pour empêcher.

**Correction / durcissement proposé (iso-sémantique).**
Faire passer la branche vectorielle de `apply_arith_op` par la logique d'`ops` plutôt
que par `into_int_value`. Le plus propre : ajouter un bras `Vec` qui réutilise
`arith_vector` (le rendre `pub(in crate::hir_codegen)` au lieu de privé) :

```rust
if let HirType::Vec { signed, .. } = result_ty {
    return ops::arith_vector(cg, op, lhs, rhs, *signed); // garde + signedness inclus
}
```

Cela réutilise un helper existant, applique la garde de division et la bonne
signedness, et reste iso-sémantique pour les chemins scalaires (inchangés). Si l'on
préfère verrouiller plutôt qu'élargir, l'alternative défensive est de rejeter le
vecteur composé en amont par un `SemanticError` E0xxx dans `assignment::compound`
(application bout-en-bout de CONV-001 : sema rejette ce que codegen ne sait pas
lowerer). Vérifier d'abord par un sample s'il existe une intention de support
`v += w` ; le sample décide entre « supporter » et « rejeter proprement ».

**Sévérité : S2** (crash de codegen ; chemin réel mais probablement peu emprunté —
aucun sample ne l'exerce, sinon il serait déjà rouge).

---

### Finding 2 — `char` arithmétique : chemin entier non coercé, mésalignement de largeur possible

**Le fait.**
Dans `ops::arith` (`arith.rs:49`) le dispatch est binaire :
`if result_ty.is_float() { … } else { chemin entier }`. `coerce_numeric` ne coerce
que `F32/F64` et `I8/I16/I32/I64` ; pour tout autre `target` (dont `HirType::Char`),
il prend le bras `_ => Ok(v)` (`numeric.rs:36`) et **ne réconcilie pas les largeurs**.
Puis le chemin entier appelle `li.into_int_value()` / `ri.into_int_value()`.

`Char` lowère en `i32`, donc le cas mono-largeur fonctionne. Mais si jamais une
opération arithmétique produisait un `result_ty == Char` avec un opérande d'une autre
largeur (p. ex. un littéral `i32` non encore élargi, ou un mélange char/int issu d'une
voie de sema tolérante), `build_int_add` recevrait deux largeurs différentes — l'IR
texte passe mais le bitcode est rejeté (le même symptôme que la note bitwise documente
dans `mod.rs:38`).

**Pourquoi c'est un risque ou un bug.**
Latent, pas confirmé déclenchable : il faut que sema stampe `unified_ty/result_ty = Char`
sur un nœud arith avec opérandes hétéro-largeur. `is_ordered` accepte `Char`
(`hir_builder/expr/binary/cmp.rs:82`) côté comparaison, et l'arith char n'est pas
explicitement interdit. Le risque est un échec d'écriture bitcode opaque plutôt qu'un
miscompile, mais il n'est pas gardé.

**Correction / durcissement proposé (iso-sémantique).**
Deux options, toutes deux iso-sémantiques sur les chemins actuels :
- (a) étendre `coerce_numeric` pour traiter `Char` comme un entier 32 bits
  (`HirType::Char => coerce_to_int(cg, v, i32)`), ce qui aligne automatiquement les
  largeurs comme pour les `I*`. C'est la SSOT de la coercition et couvre arith ET cmp.
- (b) si l'arith sur `char` n'est jamais censée exister, le confirmer par un sample
  `compile_fail` et garder le comportement actuel (documenter que `result_ty` arith est
  toujours `is_numeric`).

Je recommande (a) : peu coûteux, robuste, et rend le mésalignement non-représentable.

**Sévérité : S3** (dette de robustesse / cas limite non gardé, pas de crash observé).

---

### Finding 3 — `string == nullable` : null-deref défendu uniquement par la discipline de sema

**Le fait.**
`cmp` route vers `cmp_strings` dès que `matches!(unified_ty, HirType::String)`
(`cmp.rs:35`), AVANT le raccourci pointeur. `cmp_strings` passe les deux opérandes à
`__stringEquals(a, b)` (`cmp.rs:173`), dont l'implémentation déréférence immédiatement
les deux pointeurs (`strByteLen(a)`, `text.axle:703`). Un opérande nul → crash runtime.

`unified_ty` est stampé par sema comme `lhs.ty` quand non numérique
(`hir_builder/expr/binary/cmp.rs:68`). Pour que `String` (bare, non nullable) soit
stampé, sema exige `is_assignable(String, rhs)` ou l'inverse (`cmp.rs:51`). Un
`Nullable<String>` n'est pas assignable à `String` sans déballage, donc en pratique le
cas nul n'atteint pas `cmp_strings`. Le bare `String` n'est jamais nul par construction.

**Pourquoi c'est un risque ou un bug.**
Ce n'est PAS un bug confirmé — c'est une **dépendance non documentée** : la sûreté
mémoire de `cmp_strings` repose entièrement sur le fait que sema ne stampe jamais
`unified_ty == String` (bare) pour un opérande potentiellement nul. Si une future
règle d'assignabilité (ou une voie monomorphisée `HashMap<string,V>`, déjà mentionnée
dans le commentaire `cmp.rs:31`) relâchait cela, `cmp_strings` déréférencerait un null
sans garde. L'invariant load-bearing n'est écrit nulle part dans `ops`.

**Correction / durcissement proposé (iso-sémantique).**
Aucun changement de comportement nécessaire. Durcissement documentaire : ajouter au
`//!`/doc de `cmp_strings` l'invariant exact dont il dépend (« les deux opérandes sont
des `AxleString` non nuls — garanti par la discipline d'assignabilité de sema qui ne
stampe `unified_ty = String` que pour des opérandes `string` non nullables »). Cela
transforme une hypothèse implicite en contrat vérifiable par la prochaine personne qui
touche les règles de cmp. (Aucune garde runtime ajoutée : elle changerait la sémantique
et le coût.)

**Sévérité : S4** (info / contrat implicite à expliciter).

---

### Finding 4 — Lacunes de tests : gardes de division, shift, vecteur, pointeur, string, enum non testés

**Le fait.**
`ops/tests.rs` couvre : `add`, `cmp Less`, `bit Xor`, sext `i32+i64`, sitofp `i32+f64`,
`!bool` (scalaire + index), `neg`. Ne sont **PAS** testés dans ce module :
- la garde de division signée (`emit_signed_div_guard`) — ni le cas zéro, ni `INT_MIN/-1` ;
- la garde de division flottante (`emit_float_div_guard`) ;
- l'élision de garde par `is_const_signed_div_safe` (diviseur constant non nul) ;
- le shift gauche/droit et la réconciliation de largeur du compte (`match_shift_width`) ;
- le chemin vectoriel `arith_vector` + la garde lane-wise signée vs non signée
  (`vector_div_guard.rs`, le cas `signed=false` qui ne doit PAS aborter `255/255`) ;
- la comparaison de pointeurs (`cmp_pointers`, fast-path `icmp eq ptr` + chemin ptrtoint) ;
- la comparaison de chaînes (`cmp_strings`, `==` et `!=`) ;
- le déballage du tag d'enum avant comparaison (`is_user_enum` + `unwrap_enum_tag`) ;
- le cache CSE entier (un hit réutilise bien la même valeur SSA).

**Pourquoi c'est un risque ou un bug.**
CONV-033 exige happy-path + au moins un cas d'erreur par unité. Ici les unités les plus
**à risque sûreté** (les gardes de division, le signed/unsigned vectoriel, l'erase du
peephole) sont précisément celles sans test direct dans le module. Une régression sur
la garde `INT_MIN/-1` ou sur la distinction `signed=false` du vecteur passerait
inaperçue jusqu'à un SIGFPE/poison en aval. Le test `m.verify()` existant n'attrape pas
une garde manquante (l'IR sans garde reste valide, juste UB à l'exécution).

**Correction / durcissement proposé (iso-sémantique).**
Ajouter des tests d'IR ciblés (même moule que l'existant : compiler un `HirProgram`
minimal, inspecter le texte IR) :
- `arith_div_emits_signed_guard` : `a / b` non constant → l'IR contient les blocs
  `sdiv.guard.*` et le `or` zéro/overflow.
- `arith_div_const_divisor_elides_guard` : `a / 7` → pas de bloc `sdiv.guard`.
- `arith_vector_unsigned_div_guards_zero_only` : `<N x i>` `signed=false` → garde
  contient `vdiv.guard.rzero` mais PAS `vdiv.guard.lmin`/`ovf`.
- `cmp_pointer_eq_uses_icmp_ptr` et `cmp_string_eq_calls_stringEquals`.
- `arith_cse_reuses_ssa` : deux `(a+b)` identiques dans un bloc → un seul `add` dans l'IR.

**Sévérité : S3** (dette de tests sur des chemins critiques).

---

### Finding 5 — Messages de panique runtime inline (consolidation mineure)

**Le fait.**
Les chaînes passées à `emit_runtime_guard` comme `panic_msg` sont des littéraux inline :
`"signed division: divisor is zero or operands trigger INT_MIN / -1 overflow"`
(`arith.rs:296`), `"float division: divisor is zero"` (`arith.rs:362`), et les quatre
variantes vectorielles (`vector_div_guard.rs:40,54,85`). Le même motif existe ailleurs
dans codegen (`mem/malloc_array.rs:268,366`).

**Pourquoi c'est un risque ou un bug.**
Ce ne sont **pas** des diagnostics compilateur (CONV-008 vise `error::msg::*` /
`SemanticError::*`) — ce sont des **charges utiles runtime** embarquées dans l'IR émis,
servies sur stderr par `axle_panic_msg`. La convention établie du codegen est de les
écrire inline (motif uniforme dans tout le module). Donc pas de violation. Le seul
inconvénient : ces messages décrivent des invariants partagés (la forme `INT_MIN / -1`)
et sont dupliqués entre la voie scalaire (`arith.rs:296`) et la voie vectorielle
(`vector_div_guard.rs:85`) avec une formulation quasi identique mais non synchronisée.

**Correction / durcissement proposé (iso-sémantique).**
Optionnel et à faible priorité : centraliser ces littéraux de panique runtime dans un
petit module `ops::panic_text` (ou `labels`-adjacent) avec des `const` nommés
(`SDIV_PANIC`, `FDIV_PANIC`, `VDIV_SIGNED_PANIC`, …), de sorte que la voie scalaire et
la voie vectorielle partagent exactement la même formulation pour la même cause. Aucun
changement de comportement (mêmes octets émis). Ne pas le faire si la convention du
projet est délibérément « littéral au site du guard » — dans ce cas, laisser tel quel.

**Sévérité : S4** (cosmétique / anti-drift mineur).

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Axe | Sévérité | Action |
|---|---------|---------------|-----|----------|--------|
| 1 | `v += w` (composé vectoriel) → `into_int_value()` sur `VectorValue` : crash codegen + garde de division vectorielle contournée | `assignment/assign.rs:249` (consomme `ops::arith_int`) ; correctif = `ops::arith_vector` `arith.rs:121` | crash / sûreté logique | **S2** | router le Vec via `arith_vector`, OU rejeter en sema (E0xxx) ; un sample décide support vs rejet |
| 2 | `char` arith non coercé → mésalignement de largeur LLVM possible (échec bitcode) | `arith.rs:49`, `numeric.rs:36` | cas limite / robustesse | **S3** | traiter `Char` comme i32 dans `coerce_numeric` (rend le mésalignement non-représentable) |
| 4 | Tests absents sur gardes div (signée/float/élision), shift, vecteur signed/unsigned, ptr/string/enum cmp, CSE | `ops/tests.rs` | dette de tests (chemins critiques) | **S3** | ajouter les tests d'IR ciblés listés |
| 3 | `cmp_strings` : sûreté null dépend d'un invariant sema non documenté | `cmp.rs:35,173` ; `text.axle:703` | contrat implicite | **S4** | documenter l'invariant « opérandes non nuls » sur `cmp_strings` |
| 5 | Messages de panique runtime inline dupliqués scalaire/vecteur | `arith.rs:296,362` ; `vector_div_guard.rs:40,85` | anti-drift mineur | **S4** | (optionnel) centraliser en `const` nommés partagés |

**Verdict global.** Le module est de très bonne facture sur ses axes critiques
(signedness, gardes de division, sûreté du cache CSE, peephole sans use-after-erase,
zéro panic en production). Le seul finding actionnable à sévérité moyenne (Finding 1)
n'est techniquement pas DANS `ops/` mais dans le site appelant `assignment/`, qui
court-circuite le dispatcher `ops::arith` et perd la garde + la signedness vectorielles
— le correctif consiste précisément à réutiliser la logique d'`ops`. Le reste est de la
robustesse défensive (Finding 2), de la dette de tests sur les chemins de sûreté
(Finding 4) et de la documentation d'invariant (Finding 3).
