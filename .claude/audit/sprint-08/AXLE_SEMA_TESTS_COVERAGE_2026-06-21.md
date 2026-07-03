# Audit sprint-08 — Architecture & couverture des tests d'`axle_sema`

**Thématique** : architecture des tests de `axle_sema` (harnais inline `src/tests/`
+ harnais externe `tests/`), lacunes de couverture sur les passes critiques de
sûreté mémoire (escape / drop_insertion / refcount_balance / ownership-flow /
borrow-escape), et qualité des invariants cross-pass.

**Sévérité dominante** : S2 (lacunes de couverture sur des gardes de sûreté mémoire
dont la régression serait silencieuse). Aucune faille mémoire dans le code de
production n'a été trouvée *via ce périmètre* — l'objet ici est ce que les tests
**ne verrouillent pas**.

**Risque de régression** : NUL pour les corrections proposées. Toutes consistent à
**ajouter** des tests ou à **resserrer** une assertion existante (de `is_err()`
vers `code == Exxxx`). Aucune ne touche au code de production ni à un comportement
observable. Les suites vertes et le contrat samples restent intacts.

---

> **Re-vérification 2026-07-04 (HEAD ad2658d1)** : FINDING-01/02/04/06 **RÉSOLUS**,
> FINDING-03/05/08 **RÉSOLUS pour leur cœur** (résiduels mineurs listés par finding),
> FINDING-07 **OUVERT** (hors périmètre d'édition de cette passe — `src/tests/`,
> signalé). Le pivot structurel — le harnais sema `samples.rs` matche désormais les
> codes `EXPECT_ERROR` — est en place, ce qui ramène E0504/E0505/E0513 sous
> `cargo test -p axle_sema` comme le rapport le visait. Preuves fichier:ligne dans
> le bloc *Statut* de chaque finding.

## Cartographie du périmètre (état des lieux factuel)

Inventaire mesuré sur l'arbre :

| Zone | Fichiers `.rs` | `#[test]` (co-localisés) |
|---|---|---|
| `src/hir_builder/` | — | 283 |
| `src/hir_passes/` | 60 | 129 |
| `src/hir_checks/` | — | 88 |
| `src/hir_analyses/` | — | 84 |
| `src/assignability/` | 1 | 21 |
| `src/tests/` (harnais inline intégration) | 14 | ~120 |
| `tests/` (externe : invariants, samples, generics) | 3 | 28 |

La couverture **globale est dense**. Ce rapport ne crie pas « il manque des
tests » en général ; il cible précisément les **branches de sûreté mémoire dont la
seule garde de test vit au mauvais niveau** (couche L4 lente, ou pas du tout), et
quelques angles structurels du harnais.

Ce qui est **SAIN** et ne doit surtout pas être « corrigé » :
- `tests/invariants.rs` (externe) : excellent. 22 invariants cross-pass, chacun
  prouvant un *ordre de passe* observable (const_fold→range_check,
  escape→slot_class, inline_trivial→may_throw, tail_call sur terminateur propre,
  `call_effects` miroir de `tail_call_sites`, déterminisme byte-à-byte,
  termination conservatrice sur récursion non bornée, base-link des exceptions
  stdlib, stamp d'unwind cleanup sur alloc ctor-throw). C'est le joyau du périmètre.
- `src/tests/invariants.rs` (inline) : les invariants refcount (dec à scope-exit,
  balance inc/dec sur alias `Shared`, dec sur `break`) sont exactement les bons
  tripwires anti-double-free / anti-leak. Ne pas les diluer.
- `src/tests/pipeline_gating.rs` : verrouille proprement la double garde (succès =
  toutes les analyses post-check tournées ; erreur bloquante = pas de panic sur le
  HIR rejeté). Bien.
- `src/tests/strict_errors.rs` / `workspace.rs` / `generics.rs` : ciblés, happy +
  erreur, assertions par **code** (E0005, E0027, E0028) ou message substitué. Bon
  modèle.

---

## FINDING-01 — Le harnais sema `samples.rs` ignore l'annotation `// EXPECT_ERROR: <code>` (assertion `is_err()` seulement)

### Le fait
`crates/axle_sema/tests/samples.rs:118-135` n'assert que la **présence** d'une
erreur, jamais le **code** :

```rust
match (expect_pass, outcome) {
    (true, Ok(()))   => { passed += 1; }
    (false, Err(_))  => { /* "failed as expected" */ passed += 1; }
    (true, Err(reason)) => { failed.push(name); }
    (false, Ok(()))  => { /* expected failure but analyzed cleanly */ failed.push(name); }
}
```

Or les samples `tests/samples/compile_fail/ownership/*.axle` **portent** la
métadonnée du code attendu, mesurée :

```
4× // EXPECT_ERROR: E0501     2× // EXPECT_ERROR: E0504
1× // EXPECT_ERROR: E0505     2× // EXPECT_ERROR: E0506
4× // EXPECT_ERROR: E0513     1× // EXPECT_ERROR: E0281
```

Le seul consommateur de `EXPECT_ERROR` est le harnais **CLI** (couche L4) :
`crates/axle_cli/tests/integration/support.rs:82` (`strip_prefix("// EXPECT_ERROR:")`)
et `samples.rs:317` qui matche réellement le code. Côté sema (couche L2), la
métadonnée est ignorée.

### Pourquoi c'est un risque
Pour E0504 (transfert `own` depuis un binding seulement emprunté), E0505 (consume
conditionnel → `MaybeConsumed`), E0513 (borrow-escape : la garde anti-dangling
borrow sans région inference), la **vérification du bon code** n'existe qu'au
niveau CLI, qui exige LLVM + un build complet et ne tourne pas dans
`cargo test -p axle_sema`. Un refactor de `ownership/flow` qui ferait fuir un
borrow-escape sous un **autre** code (ou sous un E0506 générique au lieu de E0513)
passerait toujours `is_err()` au niveau sema. La régression « bon mur, mauvaise
porte » est exactement le genre de drift de diagnostic que sema doit verrouiller à
son propre niveau — c'est sa responsabilité (E0xxx est minté dans `axle_sema`).

### Correction / durcissement proposé (iso-sémantique)
Faire que le harnais sema parse l'en-tête `// EXPECT_ERROR: <code>` (réutiliser la
logique L4 déjà écrite — factoriser un petit `parse_expect_error(&str) -> Option<&str>`
réutilisable, ou la dupliquer telle quelle à 5 lignes) et, quand il est présent sur
un `compile_fail`, asserter `errs.iter().any(|e| e.code.stable_id() == expected)`
plutôt que `Err(_)`. Garder le fallback `is_err()` pour les samples sans en-tête.
Pur ajout d'assertion : aucun sample ne change, aucun comportement de production.

### Sévérité
**S2** (lacune de verrouillage sur des gardes mémoire ; le filet existe mais au
mauvais niveau et hors du test sema rapide).

> **Statut 2026-07-04 — RÉSOLU.** `crates/axle_sema/tests/samples.rs` implémente
> exactement le durcissement proposé : `parse_expect_error` (l.104+) lit les
> en-têtes `// EXPECT_ERROR:` du bloc de commentaires de tête (multi-codes,
> virgule/espace, `LEX`/`PARSE`/`E0NNN`), `FailStage::Sema(Vec<String>)` porte les
> codes produits, et un `compile_fail` à en-tête n'est vert que si
> `fail_stage_matches(&stage, &expected_codes)` (l.248-250) — le fallback
> `is_err()` est conservé pour les samples sans en-tête (doc de tête l.4-40, en
> lock-step déclaré avec le harnais CLI). Le harnais est lui-même testé :
> module `header_tests` (l.285+, 6 tests dont l'arrêt du scan au premier
> statement). La dérive « bon mur, mauvaise porte » rougit désormais au niveau
> sema rapide.

---

## FINDING-02 — `borrow_escape.rs` (E0513) et `mutate.rs` : zéro test co-localisé, zéro test sema par code

### Le fait
Mesuré :
```
hir_checks/ownership/borrow_escape.rs : 0  #[test]
hir_checks/ownership/mutate.rs        : 0  #[test]
```
Et aucun fichier sous `src/tests/` ou `tests/` n'assert `ErrorCode::E0513` (ni par
message « escapes the owner »). La seule couverture de E0513 est :
- les 4 samples `borrow_escape_compound.axle`, `return_borrow.axle`,
  `store_borrow_in_field.axle`, `let_alias_of_borrow_returned.axle` —
- qui ne sont vérifiés **par code** qu'au niveau CLI (cf. FINDING-01).

`borrow_escape.rs` est la garde anti-dangling-borrow : « un `borrowed`/`mut`
échappe à son propriétaire (retour, stockage en champ, `spawn`) ». C'est une des
quatre piliers de sûreté du modèle 4-tiers, et la plus subtile (pas de région
inference, l'exemption `this` pour le method-chaining, les chemins compound
`obj.f += b` / `arr[i] = b` / `*p = b`).

### Pourquoi c'est un risque
Une garde de sûreté mémoire de ce calibre, sans **aucun** test unitaire dans son
propre crate, est exposée à une régression silencieuse : un refactor du walker (par
ex. oubli du chemin compound, ou exemption `this` étendue par erreur à un champ)
ne casse rien dans `cargo test -p axle_sema`. Le `borrow_escape_compound.axle`
documente d'ailleurs explicitement qu'il pin le chemin compound « en isolation » —
mais ce pin ne s'arme qu'au niveau CLI.

### Correction / durcissement proposé (iso-sémantique)
Ajouter un module `#[cfg(test)] mod tests` dans `borrow_escape.rs` avec, au
minimum, le **happy + erreur** de chaque chemin couvert par le check (sur HIR monté
via `analyze_code`, comme le fait déjà `ownership/mod.rs::use_after_free_emits_e0506`) :
1. `return borrowed_param` → E0513 ;
2. `this.f = borrowed` (store simple) → E0513 ;
3. `this.f += borrowed` (compound) → E0513 (le chemin que le sample dit pinner) ;
4. `return this` (method-chaining) → **OK**, exemption `self` ;
5. un `own`/`Shared<T>` retourné → **OK** (le second-class n'est pas déclenché).
Idem pour `mutate.rs` : au moins un cas nominal (`mut` muté → OK) et un cas
d'erreur de la garde qu'il porte. Pur ajout de tests.

### Sévérité
**S2**.

> **Statut 2026-07-04 — RÉSOLU.** `borrow_escape.rs` porte 7 tests co-localisés
> couvrant les chemins demandés : `test_return_borrow_tail_expr_emits_e0513`
> (l.349), `test_return_borrow_statement_emits_e0513` (l.362),
> `test_return_borrow_via_ternary_tail_emits_e0513` (l.376),
> `test_return_borrowed_primitive_is_clean` (l.401),
> `test_store_borrow_in_array_element_emits_e0513` (l.461),
> `test_store_borrow_through_pointer_emits_e0513` (l.485),
> `test_store_borrow_into_bare_local_is_clean` (l.500) — assertion **par code
> E0513**, happy + erreur. `mutate.rs` porte 3 tests. S'y ajoutent les 4 samples
> E0513 désormais pinnés par code au niveau sema via FINDING-01 (dont
> `borrow_escape_compound.axle` et les nouveaux `s08_return_borrow_ternary.axle`
> / `s08_return_borrow_escape.axle`).

---

## FINDING-03 — `drop_insertion/` : 5 des 7 fichiers (le cœur du cleanup à scope-exit) sans test co-localisé

### Le fait
`drop_insertion/mod.rs` ne porte que **2** `#[test]`
(`test_block_yielding_owned_local_emits_no_dec`,
`test_value_block_owning_binding_gets_one_dec`). Les sous-fichiers porteurs de la
logique de décision n'ont **aucun** test :
```
drop_insertion/emit_dec.rs       0  (émission du RefcountDec)
drop_insertion/handle_stmt.rs    0  (insertion par variante de statement)
drop_insertion/returns_fresh.rs  0  (« la valeur retournée est-elle fraîche ? »)
drop_insertion/terminates.rs     0  (le statement termine-t-il le flux ?)
drop_insertion/walker_ops.rs     0
```
`terminates.rs` et `returns_fresh.rs` sont précisément les prédicats dont une
erreur produit soit un **leak** (dec manquant sur un chemin de sortie) soit un
**double-free** (dec sur une valeur transférée au caller). Leur seule couverture
est indirecte : les invariants refcount de `src/tests/invariants.rs`
(`test_shared_binding_emits_refcount_dec_at_scope_exit`,
`test_break_emits_cleanup_for_shared_binding`) et les samples.

### Pourquoi c'est un risque
La couverture indirecte par invariants est bonne mais grossière : elle compte des
`RefcountDec` sur quelques formes (`let`, alias, `break`). Elle ne couvre pas, en
unité, les prédicats fins :
- `returns_fresh` : `return new shared T()` (frais → pas de dec) vs
  `return owned_local` (transféré → pas de dec) vs `return some_field` (emprunté →
  dec du temporaire si applicable). Une inversion ici = double-free ou leak.
- `terminates` : un `throw` / `return` / `break` en milieu de bloc doit faire
  émettre les decs **avant** le terminateur ; un `if` dont les deux branches
  terminent doit être traité comme terminant. Aucun test unitaire ne pin ces
  arêtes au niveau du prédicat.

### Correction / durcissement proposé (iso-sémantique)
Ajouter, dans `terminates.rs` et `returns_fresh.rs`, des `#[cfg(test)] mod tests`
qui appellent directement le prédicat sur des `HirStmt`/`HirExpr` montés à la main
(le pattern de fixture existe déjà dans `drop_insertion/mod.rs::function_yielding_owned_local`)
— happy + cas de bascule pour chaque verdict. Au niveau intégration, ajouter à
`src/tests/invariants.rs` deux tripwires :
- `return new shared Cell()` → **zéro** RefcountDec sur la valeur retournée ;
- un `Shared<T>` libéré sur un chemin `throw` au milieu du bloc → un dec **avant**
  le `throw` ET un dec sur le chemin de fall-through (compteur `>= 2`, parallèle à
  l'invariant `break` existant).
Pur ajout.

### Sévérité
**S2**.

> **Statut 2026-07-04 — RÉSOLU pour le cœur (les deux prédicats critiques),
> résiduel mineur ouvert.** Les prédicats leak/double-free prioritaires sont
> pinnés en unité : `terminates.rs` **4** `#[test]`, `returns_fresh.rs` **5**,
> `handle_stmt.rs` **1**, `collectors.rs` **3** (le fichier a remplacé une partie
> de l'ancienne répartition), `mod.rs` **8** (contre 2 à l'audit). Résiduel
> ouvert : `emit_dec.rs` et `walker_ops.rs` restent à 0 test co-localisé, et les
> deux tripwires d'intégration proposés (« `return new shared T()` → zéro dec » ;
> « dec avant `throw` + fall-through ») ne sont pas dans `src/tests/invariants.rs`.
> Hors périmètre d'édition de cette passe — signalé pour une passe @tests.

---

## FINDING-04 — Codes de sûreté mémoire produits mais jamais asseretés par aucun test : E0504, E0505

### Le fait
Croisement « code produit par une factory » × « code asserté par un test (par
`ErrorCode::Exxxx` ou `stable_id()`) » sur tout le crate :

| Code | Sens | Produit en | Asserté par un test ? |
|---|---|---|---|
| E0504 | `own` transféré depuis un binding seulement emprunté | `ownership/flow` | **NON** (sema). Seulement sample → CLI. |
| E0505 | consume conditionnel → `MaybeConsumed`, read après merge | `error/msg/ownership.rs:33` `conditional_consume` | **NON** (sema). Seulement sample → CLI. |
| E0507 | free dans une branche unreachable | *réservé, aucune factory* | n/a (documenté réservé) |
| E0502/E0503 | réservés, raffinement de E0280 | *aucune factory* | n/a |

E0504 et E0505 sont des **factories vivantes** (mintées en production) dont la
seule épreuve par code est le sample, donc — cf. FINDING-01 — le niveau CLI
uniquement. Au niveau sema rapide, leur exactitude n'est pas verrouillée.

### Pourquoi c'est un risque
E0505 (la transition `Consumed ⊓ LiveOwned = MaybeConsumed` puis read = UAF
conditionnel) est l'un des verdicts les plus délicats du flow tracker — c'est
exactement le genre de logique de treillis où une régression silencieuse
re-classerait un `MaybeConsumed` en `LiveOwned` (faux négatif = use-after-free non
diagnostiqué). Sans test sema par code, ce faux négatif ne casse aucun test rapide.

### Correction / durcissement proposé (iso-sémantique)
Ajouter à `src/tests/invariants.rs` (ou un nouveau `src/tests/ownership_flow.rs`)
deux tests par code, sur les programmes déjà écrits dans
`tests/samples/compile_fail/ownership/conditional_consume.axle` (E0505) et
`own_from_borrow.axle` / `edge_own_arg_from_borrowed.axle` (E0504), en assertant
`errs.iter().any(|e| e.code == ErrorCode::E0505)`. Doubler chacun d'un cas
**négatif** voisin qui ne doit PAS déclencher (par ex. consume dans **les deux**
branches → pas de E0505, c'est un consume linéaire propre). Le couple
positif/négatif est ce qui pin réellement la frontière du treillis.

### Sévérité
**S2**.

> **Statut 2026-07-04 — RÉSOLU** (via le mécanisme de FINDING-01, la voie que ce
> finding désignait comme racine). E0504 et E0505 sont désormais assertés **par
> code au niveau sema** : `conditional_consume.axle` porte `// EXPECT_ERROR:
> E0505`, `own_from_borrow.axle` et `edge_own_arg_from_borrowed.axle` portent
> `// EXPECT_ERROR: E0504`, et `crates/axle_sema/tests/samples.rs` matche le code
> exact dans `cargo test -p axle_sema` (sans LLVM ni link). Résiduel mineur : pas
> encore de couple positif/négatif en unité dans `hir_checks/ownership/flow`
> (les tests co-localisés de `flow/mod.rs` couvrent E0506/E0508) — le cas
> « consume dans les deux branches → pas de E0505 » reste à pinner ; signalé.

---

## FINDING-05 — `index_signedness/` et `alloc_routing/strategy.rs` : facteurs « sema stampe, codegen lit » sans test d'unité sur le stamp

### Le fait
`hir_analyses/index_signedness/{mod,nonneg,stamp}.rs` : **0** `#[test]`.
`hir_analyses/alloc_routing/strategy.rs` : **0** (les 11 tests d'`alloc_routing`
vivent dans `alloc_routing/tests.rs` et exercent le routage, pas directement la
`strategy`). `call_effects.rs`, `loop_shape.rs`, `termination.rs` : **0** chacun.

`index_signedness` est un cas d'école du contrat CONV-001 : sema stampe
`idx_signedness` sur `HirIndex`, codegen le **lit** (`mem/index/gep.rs`) sans
re-dériver la non-négativité. Si le stamp est faux, codegen émet un GEP signé/non
signé erroné → accès hors-bornes silencieux (un débordement d'index = corruption
mémoire, priorité n°1).

### Pourquoi c'est un risque
La correction du stamp `idx_signedness` n'est verrouillée par aucune unité dans son
propre fichier. Sa couverture est entièrement indirecte (range_check au niveau
intégration teste les bornes, pas la **signedness** de l'index). `termination.rs`
est mieux loti : l'invariant `termination_does_not_claim_unbounded_recursion_terminates`
(externe) couvre le cas soundness-critique — mais `loop_shape` et `call_effects`
n'ont que l'invariant miroir `call_effect_mirrors_tail_call_sites` pour
`call_effects`, rien pour `loop_shape`.

### Correction / durcissement proposé (iso-sémantique)
Ajouter à `index_signedness/stamp.rs` un `#[cfg(test)] mod tests` qui monte un
`HirIndex` avec index littéral négatif, index `len-1`, index par paramètre i32
(inconnu), et assert le `idx_signedness` stampé attendu pour chacun — le verdict
exact que codegen lira. C'est le test qui matérialise le contrat CONV-001 pour
cette passe. Idem un test léger de `loop_shape` sur une forme canonique. Pur ajout.

### Sévérité
**S3** (dette de verrouillage sur un fait stampé ; le risque mémoire est réel mais
la couverture intégration le mitige en partie).

> **Statut 2026-07-04 — RÉSOLU pour la moitié critique (le stamp CONV-001),
> résiduel ouvert.** `index_signedness/stamp.rs` porte **7** `#[test]` et
> `nonneg.rs` **7** — le verdict exact que codegen lit est pinné en unité, comme
> demandé. `alloc_routing/tests.rs` est passé de 11 à **18** tests. Résiduel
> ouvert : `loop_shape.rs` (0), `call_effects.rs` (0 co-localisé — seul
> l'invariant externe miroir le couvre) et `alloc_routing/strategy.rs` (0 direct)
> restent sans test d'unité propre. Hors périmètre d'édition de cette passe —
> signalé.

---

## FINDING-06 — Le harnais inline désactive `require_main` globalement : la garde `main_present` (E0xxx no-main) n'est exercée nulle part en unité sema

### Le fait
`src/tests/mod.rs:40-44` :
```rust
analyze_with_opts(
    &program,
    AnalyzeOptions::with_stdlib(stdlib_metadata()).with_require_main(false),
)
```
avec le commentaire « enabling the no-main check here would force every test to
embed a stub `main` ». Le check `hir_checks/main_present.rs` (qui porte des tests
co-localisés, OK) et `hir_analyses/main_signature.rs` (**0** test) sont donc hors du
chemin de tout test d'intégration inline. La justification est raisonnable, mais la
conséquence est que **le contrat main n'est pas testé end-to-end** dans le harnais
inline ; seul `main_present.rs` le teste en isolation, et `main_signature.rs` pas du
tout.

### Pourquoi c'est un risque
`main_signature` valide la **signature** de `main` (`fn main() : void` vs
`: i32`, args). Aucun test ne pin ses verdicts. Une régression acceptant
`fn main(x : string) : float` passerait inaperçue au niveau sema.

### Correction / durcissement proposé (iso-sémantique)
Ne pas toucher au défaut `with_require_main(false)` (sain pour les fragments).
Ajouter quelques tests **ciblés** qui appellent `analyze_with_opts` avec
`with_require_main(true)` explicitement : (a) programme sans `main` → l'erreur
no-main ; (b) `fn main() : void {}` → OK ; (c) signature de `main` invalide →
le code de `main_signature`. Et un `#[cfg(test)] mod tests` dans
`main_signature.rs` pour le happy + une signature rejetée. Pur ajout.

### Sévérité
**S3**.

> **Statut 2026-07-04 — RÉSOLU.** Le défaut `with_require_main(false)` du harnais
> est intact (sain). `main_signature.rs` porte désormais son module de tests :
> `test_main_signature_run_stamps_every_function` (l.47) et
> `test_main_signature_run_non_void_main_untouched` (l.59). Le contrat no-main
> sous `require_main(true)` explicite est exercé par
> `hir_builder/mod.rs::build_hir_rejects_empty_program_when_require_main`
> (mod.rs:334-344, assert sur le message NoMainFunction), et `main_present.rs`
> garde ses tests co-localisés.

---

## FINDING-07 — Les walkers-helpers de `src/tests/invariants.rs` ont des bras `_ => None` qui peuvent rendre un invariant vacant

### Le fait
`src/tests/invariants.rs:60` (`find_in_hir_stmt`) et `:93` (`find_in_hir_expr`) se
terminent par `_ => None`. `find_in_hir_stmt` ne descend PAS dans `While`,
`DoWhile`, `ForLoop`, `ForOf`, `TryCatch`, `Throw`, `Defer`, `Synchronized`,
`Match`. `find_in_hir_expr` ne descend PAS dans `Call`, `MethodCall`, `Cast`,
`Ternary`, etc.

À noter : le helper concurrent `count_stmts_matching` (même fichier, :341) est, lui,
**exhaustif** sur les variantes de contrôle de flux (il descend dans `TryCatch`,
`Synchronized`, toutes les boucles). L'asymétrie est la faille : un helper du même
fichier prouve qu'on sait faire la descente complète, l'autre s'arrête à `_`.

### Pourquoi c'est un risque
Contrairement à un `_` de dispatcher codegen (CONV-003), ici un `_ => None` ne
cause pas de faux-positif : il fait échouer le `.expect("... not found")`
bruyamment. **Mais** il interdit d'écrire un invariant sur une expression nichée
dans un `Call`/`MethodCall`/boucle/`try` — par construction le helper ne la trouvera
jamais. Les invariants `resolved_type` (le rôle de ces helpers) sont donc
structurellement bornés aux formes binary/field/index/unary à plat. Un futur
invariant « tout argument d'appel a un `ty` concret » ne peut pas s'appuyer dessus.

### Correction / durcissement proposé (iso-sémantique)
Remplacer les helpers ad-hoc par l'infrastructure exhaustive `HirVisit` (déjà
utilisée dans `tests/invariants.rs` externe, ex. `Mirror`, `AllocIds`). Un visiteur
`HirVisit` qui collecte les `HirExpr` satisfaisant un prédicat hérite de
l'exhaustivité de `walk_hir_expr`/`walk_hir_stmt` : ajouter une variante HIR force
sa prise en compte. C'est le même principe que CONV-028 appliqué aux helpers de
test. Pur refactor de test, mêmes assertions.

### Sévérité
**S4** (qualité/robustesse du harnais ; pas de faux-pass aujourd'hui).

> **Statut 2026-07-04 — OUVERT.** Les deux `_ => None` sont toujours présents
> (`src/tests/invariants.rs:108` et `:165`) et aucun visiteur `HirVisit` ne les a
> remplacés. Toujours sans faux-pass (l'`.expect` échoue bruyamment) ; la limite
> structurelle « invariants bornés aux formes plates » demeure. Hors périmètre
> d'édition de cette passe (`src/tests/`) — signalé pour une passe @tests.

---

## FINDING-08 — Quelques passes d'optimisation sans test co-localisé (latentes pour la justesse de l'IR, pas la sûreté)

### Le fait
Sans `#[test]` co-localisé (couverture intégration seulement, voire nulle) :
`abs_idiom.rs`, `materialize_temps.rs`, `return_widening.rs`,
`monotonic_break/{pattern,rewrite}.rs`, `self_tail_call/rewrite.rs`,
`slot_class/mutation_visitor.rs`, `array_idioms/mod.rs`, et toute la famille
`loop_unroll/{nested,random_access,small_unroll,strided}.rs` +
`auto_vectorize/emit.rs`, `async_lowering/{frame,normalize,rewrite,segments}.rs`.

Ces passes sont des transformations/optimisations (pas des gardes de sûreté) :
une régression dégrade la qualité de l'IR ou rate une optimisation, sans corrompre
la mémoire. Le risque est donc moindre que pour les findings 02-05.

### Pourquoi c'est un risque
`materialize_temps` et `return_widening` réécrivent le HIR juste avant codegen ; une
réécriture incorrecte peut produire un HIR que codegen lit de travers. `async_lowering`
(frame/segments) construit la state-machine — une erreur de segmentation des
suspensions est un bug fonctionnel difficile à attraper sans test ciblé. Aucun de
ces fichiers n'a de tripwire propre.

### Correction / durcissement proposé (iso-sémantique)
Prioriser `materialize_temps.rs` et `return_widening.rs` (proches du transcript
codegen) : un `#[cfg(test)] mod tests` happy + une forme-limite chacun. Pour
`async_lowering`, au moins un test d'intégration `compile_pass` exerçant une `async
fn` à ≥2 suspensions (vérifier qu'un segment par await est produit). Le reste
(loop_unroll, auto_vectorize/emit) est couvert indirectement par les samples perf ;
documenter ce choix plutôt que sur-tester. Pur ajout.

### Sévérité
**S4**.

> **Statut 2026-07-04 — RÉSOLU** (pour la priorisation que ce finding fixait).
> Les deux passes proches du transcript codegen sont testées :
> `materialize_temps.rs` **2** `#[test]`, `return_widening.rs` **3**.
> `async_lowering/mod.rs` porte **13** tests co-localisés, et le corpus contient
> `compile_pass/concurrency/async_fn_multi_await.axle` (≥2 suspensions) plus la
> famille `async_*` (if-await, match-await, void, event-loop). Le reste
> (loop_unroll, auto_vectorize/emit) demeure couvert par les samples perf,
> conformément au choix documenté ici même.

---

## Tableau de synthèse priorisé

| # | Finding | Zone | Sévérité | Effort | Risque régression | Statut 2026-07-04 |
|---|---|---|---|---|---|---|
| 01 | Harnais sema `samples.rs` ignore `// EXPECT_ERROR:` → seul `is_err()` ; codes mémoire vérifiés au seul niveau CLI | `tests/samples.rs` | **S2** | Faible | Nul | **RÉSOLU** — `parse_expect_error` + match par code + 6 `header_tests` |
| 02 | `borrow_escape.rs` (E0513) + `mutate.rs` : 0 test co-localisé, 0 test sema par code | `hir_checks/ownership/` | **S2** | Moyen | Nul | **RÉSOLU** — 7 tests E0513 (happy+erreur) + 3 tests `mutate.rs` |
| 03 | `drop_insertion/{terminates,returns_fresh,emit_dec,handle_stmt,walker_ops}.rs` : 0 test ; prédicats leak/double-free fins non pinnés | `hir_passes/drop_insertion/` | **S2** | Moyen | Nul | **RÉSOLU (cœur)** — terminates 4, returns_fresh 5, handle_stmt 1, collectors 3 ; résiduel : emit_dec/walker_ops 0, tripwires intégration absents |
| 04 | E0504 / E0505 (own-from-borrow, consume conditionnel) produits mais jamais asseretés par un test sema | `hir_checks/ownership/flow` | **S2** | Faible | Nul | **RÉSOLU** — pinnés par code au niveau sema via F-01 ; résiduel : pas de négatif-voisin en unité |
| 05 | `index_signedness/` (stamp CONV-001) + `loop_shape`/`call_effects`/`strategy` : stamp non testé en unité | `hir_analyses/` | **S3** | Faible | Nul | **RÉSOLU (stamp)** — stamp.rs 7 + nonneg.rs 7 ; résiduel : loop_shape/call_effects/strategy 0 |
| 06 | Harnais inline désactive `require_main` ; `main_signature.rs` non testé | `tests/mod.rs`, `hir_analyses/main_signature.rs` | **S3** | Faible | Nul | **RÉSOLU** — 2 tests dans main_signature.rs + test no-main sous require_main(true) |
| 07 | Helpers de test `find_in_hir_*` avec `_ => None` → invariants bornés aux formes plates | `src/tests/invariants.rs` | **S4** | Faible | Nul | **OUVERT** — `_ => None` toujours aux l.108/165 ; signalé |
| 08 | Passes d'optim (materialize_temps, return_widening, async_lowering, …) sans test co-localisé | `hir_passes/` | **S4** | Variable | Nul | **RÉSOLU** — materialize_temps 2, return_widening 3, async_lowering 13 + sample multi-await |

### Lecture d'ensemble
La couverture d'`axle_sema` est globalement **forte** (≈700 tests, des invariants
cross-pass de très bonne facture). Le **point dur** est structurel et unique : la
vérification par **code exact** des diagnostics de sûreté mémoire les plus subtils
(E0504/E0505/E0513) ne s'arme qu'au niveau **CLI** (L4, lent, LLVM requis) parce
que le harnais sema `samples.rs` se contente de `is_err()` (FINDING-01). Tout le
reste (02-04) découle de ce choix : les gardes existent, les samples existent, mais
le filet rapide du crate sema ne les attrape pas par code. Corriger FINDING-01 +
ajouter les couples positif/négatif des findings 02-04 ramène la sûreté mémoire
sous le test sema rapide, là où elle doit vivre — sans toucher une ligne de
production.

**Post-scriptum 2026-07-04** : c'est exactement ce qui a été fait. Le point dur
structurel (FINDING-01) est levé, les gardes E0513/E0504/E0505 sont sous
`cargo test -p axle_sema` par code exact, et les prédicats fins de
`drop_insertion` / le stamp `index_signedness` sont pinnés en unité. Restent
trois résiduels mineurs, tous côté harnais/tests (hors périmètre de cette
passe de vérification) : (a) FINDING-07 — les helpers `find_in_hir_*` à
`_ => None` ; (b) FINDING-03 — `emit_dec.rs`/`walker_ops.rs` sans test
co-localisé + les deux tripwires d'intégration (`return new shared` → 0 dec ;
dec-avant-`throw`) ; (c) FINDING-05 — `loop_shape`/`call_effects`/`strategy`
sans unité propre. À router vers @tests.
