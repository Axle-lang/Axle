# Audit sprint-08 — `axle_sema::hir_checks::flow` (analyse de flot)

**Thématique.** Analyse de flot du front-end : init-avant-usage,
`return` sur tous les chemins (E0001), retour-vide en fonction non-void
(E0009), `break`/`continue` hors boucle (E0008/E0013), condition non-bool
(E0001). Périmètre lu intégralement :
`crates/axle_sema/src/hir_checks/flow/{mod,reachable_return,bare_return,bool_condition,break_continue}.rs`,
plus le moteur de terminaison partagé qu'il consomme
`crates/axle_hir/src/control_flow.rs` (L1, hors dossier mais cœur de la
règle « return sur tous les chemins »).

**Sévérité dominante.** S2 (un invariant supposé par codegen mais vérifié
par aucune passe sema → ICE sur entrée valide-à-parser ; plus la lacune
d'init-avant-usage que le doc du module annonce mais qui n'existe pas).

**Risque de régression des corrections proposées.** Faible. Aucune touche
le comportement des programmes valides existants ; les ajouts sont des
diagnostics nouveaux sur des programmes aujourd'hui acceptés par erreur
(ou qui crashent en codegen), et des gardes de non-cascade. Chaque
correction est calibrée iso-sémantique et accompagnée du test qui la
protège.

---

## 1. Aucune analyse d'init-avant-usage — un `let x : T;` lu avant affectation déclenche un ICE codegen, pas un diagnostic sema

### Le fait

Le doc du module annonce explicitement le thème :

> `flow/mod.rs` — `//! Control-flow validity + reachability checks.`

et la consigne d'audit le réclame (« init avant usage »). Or **aucun des
quatre fichiers du dossier** ne porte d'analyse d'affectation définie. Le
seul filet est `is_non_unit` + `reachable_return` (terminaison), qui ne
dit rien de l'état d'initialisation d'un local.

Côté lowering, un local **sans initialiseur** est parfaitement accepté
(`var_decl.rs:43`, `let init = decl.initializer.as_ref().map(...)` →
`init: None`), et le test `uninitialized_untyped_decl_falls_back_to_unit`
(`var_decl.rs:308`) fige même ce comportement. Le parser accepte
`let x : i32;` (vérifié : `axle build /tmp/uninit.axle` passe le parsing
et atteint codegen).

Codegen, lui, **suppose** l'inverse — il existe un message d'invariant :

```
crates/axle_codegen/src/error/msg/invariants.rs:430
"Direct local `{}` must have an initialiser — sema invariant violated"
```

Reproduction de bout en bout :

```axle
fn main() : i32 {
    let x : i32;
    return x;     // lecture avant toute affectation
}
```
```
error[CODEGEN]: Internal codegen error:
Direct local `x` must have an initialiser — sema invariant violated
```

(`let x : i32; x = 5; return x;` compile — la lecture-avant-affectation
est le seul chemin fautif ; le slot n'est jamais matérialisé.)

### Pourquoi c'est un risque ou un bug

1. **Contrat « sema décide, codegen lit » rompu (CONV-001).** Codegen
   s'appuie sur un fait — « tout `Direct` local a un initialiseur / a été
   affecté avant lecture » — qu'aucune passe sema ne stampe ni ne
   vérifie. Le fait est *re-supposé* au lieu d'être *garanti en amont*.
2. **ICE au lieu d'un E-code.** Un programme qui parse correctement
   produit un `Internal codegen error` (mauvaise UX, faux signal de bug
   compilateur) au lieu d'un diagnostic ariadne pointant la lecture
   fautive. C'est exactement le « faux négatif d'usage non initialisé »
   ciblé par l'audit.
3. **Faux négatif latent vers la sûreté mémoire.** Aujourd'hui le filet
   est l'`internal_err` codegen (donc pas d'UB : le binaire n'est pas
   produit). Mais c'est un garde fortuit, en bout de chaîne, sur *un seul*
   chemin de lowering ; tout autre chemin (un local pointeur lu non
   initialisé via une forme que ce garde ne couvre pas) chargerait un
   `undef` — pointeur indéfini déréférencé. La garantie repose sur la
   robustesse d'un message d'erreur codegen, pas sur une analyse.

### Correction / durcissement proposé (iso-sémantique)

Ajouter dans `flow/` un fichier `definite_assignment.rs` (un
`HirVisit` à état) qui, par fonction, suit l'ensemble des locals
« sûrement affectés » le long du flot (un treillis d'intersection aux
jointures `if`/`match`/boucles, init = paramètres ∪ locals avec
initialiseur) et émet un nouveau E-code (réutiliser un des codes retirés
E0010/E0011/E0012, cf. `error/code.rs:5`) sur toute *lecture* d'un local
pas encore sûrement affecté. Le moteur de jointure peut réutiliser
`control_flow::block_terminates` pour ignorer les branches divergentes
(un chemin qui `return`/`throw` ne contribue pas à l'intersection). Mettre
à jour `flow/mod.rs::check` pour l'invoquer, et le doc `sema/checks/*`
(CONV-035).

Strictement iso-sémantique : les programmes valides (tout local lu est
affecté avant) restent verts ; seuls les programmes aujourd'hui *ICE en
codegen* deviennent des `compile_fail` propres. Le message
d'invariant codegen `invariants.rs:430` devient alors un vrai invariant
garanti (il ne peut plus être atteint).

**Sévérité : S2** (contrat sema↔codegen rompu + diagnostic manquant ;
borde S1 par le risque pointeur-undef si un autre chemin de lowering
contourne le garde codegen).

---

## 2. `is_non_unit` ne court-circuite pas `HirType::Error` → E0001 en cascade sur une fonction au type de retour déjà errroné

### Le fait

`flow/mod.rs:39-42` :

```rust
if is_non_unit(&f.return_type) {
    bare_return::check_function(f, errors);
    reachable_return::check_function(f, &program.types, errors);
}
```
```rust
fn is_non_unit(ty: &axle_hir::HirType) -> bool {
    !matches!(ty, axle_hir::HirType::Unit)
}
```

`HirType::Error` (le placeholder de sous-arbre déjà-diagnostiqué,
`ty/mod.rs:166`) n'est **pas** `Unit`, donc `is_non_unit` renvoie `true`
et la fonction passe par `reachable_return` / `bare_return`. Si son corps
ne termine pas, un **E0001 « missing return » s'empile** sur le
diagnostic d'origine.

Le reste du fichier garde pourtant `Error` partout ailleurs :
`bool_condition::require_bool` tolère `HirType::Bool | HirType::Error`
(`bool_condition.rs:51` côté match_expr), `match_expr` saute
l'exhaustivité quand le scrutinee est `Error` (`match_expr/mod.rs:102`).
La règle de flot est la seule à ne pas court-circuiter `Error`.

### Pourquoi c'est un risque ou un bug

Cascade de diagnostics : une seule annotation de retour fautive peut
produire deux erreurs (la vraie + un E0001 trompeur), ce que la politique
d'erreurs cherche à éviter (« short-circuit on `HirType::Error` instead
of cascading follow-up errors », `ty/mod.rs:162-165`).

**Calibrage honnête sur la reproductibilité.** Sur le chemin le plus
courant — type de retour *introuvable* — `resolve_type` retombe
apparemment sur `Unit` (testé : `fn f() : NoSuchType { ... }` ne produit
que E0014, pas de E0001 supplémentaire). Le défaut n'est donc *pas*
déclenché par le cas le plus fréquent ; il reste latent pour toute
résolution de type de retour qui produit réellement `HirType::Error`
(sous-arbre de type errroné). C'est une garde de cohérence/anti-cascade,
pas un bug à reproduction garantie aujourd'hui.

### Correction / durcissement proposé (iso-sémantique)

Exclure `Error` du déclenchement, par symétrie avec le reste du fichier :

```rust
fn is_non_unit(ty: &axle_hir::HirType) -> bool {
    !matches!(ty, axle_hir::HirType::Unit | axle_hir::HirType::Error)
}
```

Iso-sémantique : ne change rien pour les types réels (un `i32` reste
non-unit) ; supprime seulement un E0001 redondant sur une fonction déjà
en erreur. Ajouter un test
`test_reachable_return_errored_return_type_no_cascade`.

**Sévérité : S3** (qualité de diagnostic / anti-cascade ; reproductibilité
actuelle faible mais le trou est réel et incohérent avec les voisins).

---

## 3. `break_continue` : la condition `while`/`do-while` et l'itérable `for-of` ne sont jamais visités → faux négatif latent

### Le fait

`break_continue.rs:39-77`. Le bras `ForLoop` est soigneusement écrit pour
visiter `init`/`cond`/`update` **à la profondeur extérieure** (avant le
bump), avec un commentaire qui explique pourquoi (un `break` dans
`for (;; { break; })` appartient à la boucle englobante). En revanche :

```rust
HirStmtKind::While(w) => {
    self.loop_depth += 1;
    walk_hir_block(self, &w.body);   // w.condition jamais visitée
    self.loop_depth -= 1;
    return;
}
HirStmtKind::DoWhile(dw) => {
    self.loop_depth += 1;
    walk_hir_block(self, &dw.body);  // dw.condition jamais visitée
    self.loop_depth -= 1;
    return;
}
HirStmtKind::ForOf(fo) => {
    self.loop_depth += 1;
    walk_hir_block(self, &fo.body);  // fo.iterable jamais visité
    self.loop_depth -= 1;
    return;
}
```

Les trois bras font `return` **après n'avoir marché que le corps**, donc
le `walk_hir_stmt` final (qui, lui, visiterait la condition / l'itérable —
cf. `visitor/visit.rs:129-153`) n'est jamais atteint. Un `break` /
`continue` enfoui dans un block-expr porté par la condition `while`/`do`
ou l'itérable `for-of` est **silencieusement ignoré** par le checker.

### Pourquoi c'est un risque ou un bug

Asymétrie de couverture : la même classe de construction
(block-expr porteur d'un `break` dans une position « autour du corps ») est
correctement gérée pour `ForLoop` et trouée pour `While`/`DoWhile`/`ForOf`.
Pour `for-of`, l'itérable est clairement évalué **à la profondeur
extérieure** ; un `break` y figurant cible une boucle englobante et
devrait soit résoudre vers elle, soit (sans englobante) déclencher E0008.
Le checker n'en voit rien.

**Calibrage honnête sur la reproductibilité.** La grammaire actuelle
refuse un block-expr en position de condition (`while ({ break; true })`)
et un itérable parenthésé complexe en `for-of` (les deux testés →
`PARSE Error`). Le faux négatif n'est donc **pas atteignable par la
syntaxe de surface aujourd'hui**. C'est une lacune de robustesse
(defense-in-depth) : dès qu'un désucrage ou une évolution de grammaire
fera passer un block-expr dans ces positions, le trou s'ouvre sans
qu'aucun test ne le signale, contrairement au bras `ForLoop` qui est, lui,
verrouillé par deux tests.

### Correction / durcissement proposé (iso-sémantique)

Pour `ForOf`, visiter l'itérable à la profondeur extérieure avant le bump,
comme `ForLoop` le fait de son `init` :

```rust
HirStmtKind::ForOf(fo) => {
    self.visit_expr(&fo.iterable);   // évalué autour du corps → depth extérieure
    self.loop_depth += 1;
    walk_hir_block(self, &fo.body);
    self.loop_depth -= 1;
    return;
}
```

Pour `While`/`DoWhile`, la condition appartient sémantiquement à la boucle
elle-même ; le choix minimal et sûr est de la visiter à la profondeur
*intérieure* (un `break` dans la condition d'une boucle qu'on est en train
d'exécuter cible cette boucle). Au minimum, la visiter — ne pas la sauter.
Sur les programmes valides actuels (aucune condition/itérable ne porte de
`break`) le comportement est inchangé.

Ajouter trois tests miroirs de ceux du `ForLoop`
(`for_init_break_*`) : `for_of_iterable_break_*`, et — quand la grammaire
le permettra — `while_cond_*`.

**Sévérité : S3** (faux négatif latent, non atteignable en surface
aujourd'hui ; incohérence de robustesse avec le bras `ForLoop` voisin).

---

## 4. `control_flow.rs` (moteur de terminaison partagé) n'a aucun test unitaire propre

### Le fait

`block_terminates` / `stmt_terminates` / `body_can_break` /
`expr_can_break` (`axle_hir/src/control_flow.rs`) est la fonction
load-bearing qui décide « return sur tous les chemins » pour
**deux** consommateurs qui « ne peuvent pas diverger » (le module doc le
dit, l.4-6) : `reachable_return` (E0001) et
`hir_passes::drop_insertion`. Or :

```
$ grep -c '#[test]' crates/axle_hir/src/control_flow.rs
0
```

Aucun `#[cfg(test)] mod tests`. La seule couverture est *indirecte*, via
les tests de `reachable_return`, qui exercent While / DoWhile / ForLoop /
Synchronized / TryResources / If — **mais pas** :
- le bras `TryCatch` (`control_flow.rs:69-78`), le plus complexe :
  `finally termine OU (try termine ET tous les catches terminent)` ;
- les chemins `expr_can_break` pour `Match` / `Ternary` / `If`-expr
  (`control_flow.rs:184-194`) ;
- le bras `Defer` de `stmt_can_break` (`control_flow.rs:142`).

### Pourquoi c'est un risque ou un bug

CONV-032/033 : chaque unité doit avoir happy-path **et** cas d'erreur.
Une fonction partagée, à dérive volontairement empêchée (le module doc en
fait un argument), sans test propre, est exactement le type de code où une
régression d'un bras (p. ex. inverser le `OU`/`ET` du `TryCatch`)
passerait `cargo test` du *consommateur* sans broncher tant que le
consommateur n'exerce pas ce bras — ce qui est le cas aujourd'hui pour
`TryCatch`. La logique `finally OU (try ET catches)` est précisément celle
où une erreur booléenne est facile et silencieuse.

### Correction / durcissement proposé (iso-sémantique)

Ajouter un `#[cfg(test)] mod tests` dans `control_flow.rs` couvrant chaque
bras de `stmt_terminates` et de `*_can_break`, en happy + cas négatif.
Prioritaire : `try/catch/finally` (les quatre combinaisons : finally-qui-
termine ; try+tous-catches ; try-termine-mais-un-catch-non ; aucun) et
`expr_can_break(Match { un bras qui break })`. Pur ajout de tests, zéro
changement de comportement.

**Sévérité : S3** (dette de test sur du code critique anti-dérive).

---

## 5. (Honnête) Ce qui est SAIN — à ne pas « corriger »

Pour éviter une correction destructrice, voici les points vérifiés
**corrects** dans le périmètre :

- **`reachable_return` délègue à `control_flow::block_terminates(..,
  tail_is_exit=true)`** : le choix de partager le moteur avec
  `drop_insertion` est exactement la bonne défense anti-dérive (CONV-001
  appliqué). La distinction `tail_is_exit` est correcte et documentée.
- **Terminaison des boucles infinies** : `while(true)`/`do..while(true)`
  sans `break`, `for(;;)` sans condition → divergence, pas
  fall-through. `body_can_break` est **conservateur** dans le bon sens
  (au moindre `break` potentiel, la boucle est jugée capable de tomber au
  travers → on exige un return) : pas de faux négatif côté E0001. Les cas
  limites (break dans un block-expr imbriqué, dans un `if`, dans un
  `match`) sont couverts (`expr_can_break`).
- **Le scan top-level `Return | Throw`** de `block_terminates:38-42` ne
  matche que les *kinds de premier niveau* ; un `Return` niché dans un
  bras `if` n'est pas faussement compté (test
  `if_only_then_returns_does_not_terminate`). Correct.
- **`match` en position statement** : vérifié — la grammaire n'accepte le
  `match` qu'en position expression (tail/initialiseur). Un `match` final
  dont les bras `return` devient `block.result` (`tail_is_exit` le
  couvre) ; il n'existe pas de chemin de surface produisant un
  `HirStmtKind::Expression(Match)` final dont les bras divergent. Donc
  **pas** de faux positif E0001 sur le match (j'avais soupçonné un trou,
  il est fermé par le parser).
- **`bool_condition`** : couvre `if`/`while`/`do-while`/`for`(cond), saute
  correctement `for(;;)` sans condition et `for-of` (pas de condition
  bool). Tolère `HirType::Error` en amont (pas de cascade ici).
- **`bare_return`** : `HirVisit` exhaustif, ne flag que `Return(None)`,
  n'est invoqué que pour les fonctions non-Unit. Correct.
- **`break_continue`** : la résolution `loop_depth` est juste pour les cas
  atteignables (nesting, for-init/update à la profondeur extérieure,
  innermost wins) — bien testé. Seul le trou condition/itérable du §3
  reste (latent).
- **Pas d'`unwrap`/`expect`/`panic` de production** dans le périmètre
  (CONV-021/023) ; spans réels propagés (les `Span::dummy()` sont
  cantonnés aux `#[cfg(test)]`, CONV-024) ; pas de string/seuil hardcodé,
  messages via les factories `SemanticError::*` (CONV-008) ; fichiers tous
  < 450 lignes prod.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Iso-sém. | Reproductible aujourd'hui |
|---|---------|---------------|----------|----------|----------------------------|
| 1 | Aucune analyse init-avant-usage ; `let x:T;` lu → ICE codegen au lieu d'un E-code (invariant codegen non garanti par sema) | `flow/mod.rs` (absent) ; `hir_builder/stmt/var_decl.rs:43` ; `axle_codegen/.../invariants.rs:430` | **S2** | oui | **oui** (`let x:i32; return x;` → Internal codegen error) |
| 2 | `is_non_unit` ne court-circuite pas `HirType::Error` → E0001 en cascade | `flow/mod.rs:39,48-50` | S3 | oui | partiellement (dépend du chemin produisant `Error` ; pas sur type introuvable) |
| 3 | `break_continue` ne visite pas la condition `while`/`do` ni l'itérable `for-of` → faux négatif | `flow/break_continue.rs:39-77` | S3 | oui | non (grammaire refuse les block-expr en ces positions) — latent |
| 4 | `control_flow.rs` (moteur terminaison partagé) sans test propre ; `TryCatch`/`expr_can_break(Match)` non couverts | `axle_hir/src/control_flow.rs` (tout) | S3 | oui | n/a (dette de test) |

**À traiter en premier : #1** — c'est le seul à reproduction garantie sur
entrée valide-à-parser, il rompt le contrat sema↔codegen, et il *est* le
thème « init avant usage » que le doc du module annonce sans
l'implémenter. Les #2/#3/#4 sont des durcissements de cohérence et de
robustesse, sans impact sur les programmes valides.
