# Audit — `axle_sema::hir_passes` boucles : `monotonic_break/` + `self_tail_call/`

**Thématique** : optimisations de boucle HIR-niveau — réécriture *monotonic-flag → break* et *self-tail-recursion → loop (TRE)*. Les deux passes mutent le HIR « en place » dans `run_post_check` et changent la **structure de contrôle**, donc la sémantique d'arrêt de la boucle/fonction. C'est l'axe de risque maximal : une mauvaise garde produit un binaire qui s'arrête trop tôt (break prématuré) ou trop tard, sans aucun diagnostic.

**Sévérité dominante** : **S2** (un miscompile de la sémantique d'arrêt sur une source légale mais inhabituelle), assorti de plusieurs S3/S4 de durcissement et de lacunes de tests.

**Risque de régression des corrections proposées** : **faible**. Toutes les corrections sont des *resserrements de garde* (rejeter plus de cas) ou des *robustesses défensives* — elles ne peuvent que faire retomber un cas dans le chemin non-optimisé (recursion réelle / phi-shuffle), strictement iso-sémantique pour tout programme correct, et corrigent un cas aujourd'hui faux.

Périmètre lu intégralement :
- `monotonic_break/mod.rs`, `monotonic_break/pattern.rs`, `monotonic_break/rewrite.rs`
- `self_tail_call/mod.rs`, `self_tail_call/rewrite.rs`
- contexte croisé : `hir_passes/pipeline.rs` (ordonnancement), `hir_passes/mod.rs::next_local_id`, `axle_hir::control_flow::block_terminates`, `axle_hir::expr` (`HirLValue`, `HirExprKind::{Assign,Compound,AddrOf,Lambda,Spawn}`), `HirLambda`, `is_by_value_scalar`.

---

## Finding 1 — `monotonic_break` : une affectation **dynamique** du flag dans le corps casse la monotonicité supposée → **break prématuré** (changement de sémantique d'arrêt)

### Le fait

La sûreté de la réécriture repose sur l'invariant « une fois `true`, reste `true` » (monotonie). Cet invariant est censé être garanti par deux gardes :

1. `ForbiddenLocals::visit_expr` (`monotonic_break/pattern.rs:55-78`) qui disqualifie un local seulement s'il est la cible d'un `Assign(BoolLiteral(false))`, d'un `Compound`, ou d'un `AddrOf` :

```rust
HirExprKind::Assign(HirAssignExpr { target, value }) => {
    if let Some(id) = target.as_local() {
        if matches!(value.kind, HirExprKind::BoolLiteral(false)) {   // pattern.rs:58
            self.forbidden.insert(id.0);
        }
    }
    walk_hir_expr(self, expr);
}
```

2. `then_assigns_true` (`pattern.rs:137-141`) qui exige qu'**au moins** un `Assign(flag, BoolLiteral(true))` existe dans le `then_block`.

Le trou : une affectation `flag = <expr dynamique>` (toute valeur qui **n'est pas** le littéral `false`) n'est **jamais** mise en `forbidden`. La garde ne couvre que le littéral `false`. Or une source légale peut écrire, dans le `then_block` lui-même :

```text
let escaped : bool = false;
for (iter of 0..N) {
    if (!escaped) {
        escaped = true;          // satisfait then_assigns_true
        ... ;
        escaped = (x > y);       // affectation DYNAMIQUE, non interdite
    }
}
```

Toutes les gardes passent : corps = un seul `if` (`pattern.rs:89`), pas d'`else` (`pattern.rs:105`), condition `!Local(escaped)` de type `Bool`, `escaped` absent de `forbidden`, et `then_assigns_true` vrai grâce au premier `escaped = true`. La passe applique donc `rewrite_body_with_break` (`mod.rs:124-127`).

### Pourquoi c'est un risque / un bug

Après réécriture, le corps devient `if (escaped) { break; } …then.stmts`. Si à une itération `x > y` est faux, `escaped` redevient `false` dans la sémantique d'origine — la boucle aurait continué à exécuter le corps. Dans le code réécrit, `escaped` peut valoir `true` à l'entrée de l'itération suivante (selon la dernière écriture) et déclencher un `break` que l'original n'aurait jamais fait — ou inversement ne pas breaker alors que l'original le faisait. **C'est précisément la transformation qui change la sémantique d'arrêt** que cet axe d'audit traque : le binaire sort de la boucle au mauvais moment, sans aucun diagnostic. La doc du module (`mod.rs:42-44`) affirme l'invariant monotone mais la garde ne le prouve pas pour les affectations non-littérales.

C'est aujourd'hui peu probable sur le corpus (le shape canonique Mandelbrot n'a qu'un `flag = true`), mais c'est une source **légale** qui compile en silence vers un binaire faux : S2 (miscompile logique), bordant S1 si la boucle pilote une allocation/un index dérivé du nombre d'itérations.

### Correction / durcissement proposé (iso-sémantique)

Resserrer `ForbiddenLocals` : une cible `Local` d'un `Assign` doit être interdite dès que la valeur **n'est pas** `BoolLiteral(true)`. Seul `flag = true` préserve la monotonie ; tout le reste (`false`, expr dynamique, appel) la casse.

```rust
HirExprKind::Assign(HirAssignExpr { target, value }) => {
    if let Some(id) = target.as_local() {
        // Monotone ⇔ la seule écriture autorisée est le littéral `true`.
        // Toute autre valeur (false, bool dynamique, résultat d'appel)
        // peut faire retomber le flag à false → disqualifié.
        if !matches!(value.kind, HirExprKind::BoolLiteral(true)) {
            self.forbidden.insert(id.0);
        }
    }
    walk_hir_expr(self, expr);
}
```

Effet : le cas dynamique retombe dans le chemin non-optimisé (phi-shuffle conservé) — iso-sémantique, et le shape canonique (`flag = true` seul) reste optimisé. Ajouter un test `rejects_when_flag_assigned_dynamic_value` (voir Finding 6).

**Sévérité : S2.**

---

## Finding 2 — `monotonic_break` : la garde monotonie ne descend pas dans les **corps de lambda** (`HirExprKind::Lambda(LambdaId)`)

### Le fait

`Lambda` ne porte pas son corps inline : `HirExprKind::Lambda(LambdaId)` (`axle_hir/src/expr/mod.rs:316`) référence un corps stocké séparément dans `HirProgram.lambdas[id]` (`HirLambda`, `program/function.rs:394-404`). Le scanner `ForbiddenLocals` ne reçoit que `&f.body` (`mod.rs:96`) ; le `walk_hir_expr` sur un `Lambda` ne visite que l'id, **jamais** les statements du corps de la lambda. Une lambda qui capturerait `flag` et l'affecterait `false` ne serait donc pas vue par la garde.

### Pourquoi c'est un risque / un bug

Aujourd'hui **non exploitable** : la capture de closure est explicitement rejetée par codegen (`expr/call_target.rs:52` « Closure captured as a local. **Codegen rejects.** » ; `stmt/mod.rs:300` « Closure-capture is unsupported »). Une lambda ne peut donc pas muter le `flag` extérieur dans le code accepté. C'est un *latent* : le jour où la capture par référence est implémentée, cette passe deviendra silencieusement non-sûre (même classe que Finding 1, mais via un canal que la garde n'inspecte pas du tout). À documenter explicitement comme pré-condition, sinon le futur dev de la capture n'a aucun signal.

### Correction / durcissement proposé (iso-sémantique)

Deux options, par ordre de préférence :

1. **Garde défensive immédiate** : disqualifier tout flag dont l'id apparaît dans n'importe quelle `HirExprKind::Lambda` atteignable — au minimum, traiter la présence d'une `Lambda` dans le corps de fonction comme rendant *tous* les locaux non-monotones (conservateur, retombe sur le chemin lent). Coût quasi nul vu la rareté.
2. À défaut, ancrer la pré-condition par un commentaire intemporel dans le `//!` du module et un `debug_assert!`-libre rappel dans `process_function` : « la monotonie n'est prouvée que parce que la capture-closure est rejetée par codegen ; si la capture par référence atterrit, étendre `ForbiddenLocals` aux corps de `program.lambdas`. »

L'option 1 est strictement iso-sémantique (n'optimise pas un corps contenant une lambda — cas non ciblé par Mandelbrot).

**Sévérité : S3** (latent, non exploitable dans l'état actuel, mais piège pour une évolution).

---

## Finding 3 — `monotonic_break/rewrite.rs` : `then_block.result` hoisté sans garde, et `result` de corps de boucle silencieusement réécrit

### Le fait

`detect_monotonic_flag_pattern` vérifie `body.result.is_some()` (`pattern.rs:89`) **mais pas** `then_block.result`. À la réécriture :

```rust
body.stmts = new_stmts;
body.result = then_block.result;   // rewrite.rs:37
```

Le `result` (expression-tail) du `then_block` est promu en `result` du corps de la boucle.

### Pourquoi c'est un risque / un bug

Dans l'état actuel, le `result` d'un corps de boucle est mort (un corps de `ForOf` ne « rend » pas de valeur — cf. `HirBlock` doc `stmt/mod.rs:95`), donc l'effet observable est nul. C'est néanmoins une **promotion non vérifiée** : la détection a refusé un `body.result` non vide mais accepte tacitement un `then_block.result` non vide, qu'elle déplace. Si une évolution future rend le tail-result d'un corps de boucle signifiant (ou si une passe en aval lit `body.result`), ce déplacement deviendra un bug silencieux. La logique « la détection refuse X mais la réécriture déplace X » est une asymétrie fragile.

### Correction / durcissement proposé (iso-sémantique)

Soit refuser le pattern quand `then_block.result.is_some()` dans `detect_from_if_stmt` (cohérent avec le refus de `body.result`), soit, si l'on veut le garder permissif, le réécrire comme un statement explicite plutôt qu'en `body.result`. La première option est la plus simple et iso-sémantique (le `then_block.result` d'un `if`-statement est de toute façon Unit/jeté) :

```rust
// dans detect_from_if_stmt, après le filtre else/condition :
if if_stmt.then_block.result.is_some() {
    return None;
}
```

**Sévérité : S4** (robustesse / cohérence ; effet observable nul aujourd'hui).

---

## Finding 4 — `self_tail_call` : si **toutes** les sorties sont des tail-self-returns réécrits, le `while(true)` devient une boucle infinie là où l'original déclenchait un stack-overflow

### Le fait

Éligibilité : `block_terminates(&f.body, true)` (`self_tail_call/mod.rs:78`). Une fonction sans cas de base — `fn loop(n) { return loop(n+1); }` — *termine* au sens de `block_terminates` (toute feuille est un `return`, `control_flow.rs:40-42`). Elle est donc éligible, et chaque tail-self-return est réécrit en `continue` (`rewrite.rs:93-99`), produisant un `while(true)` dont aucune feuille ne sort → boucle infinie.

### Pourquoi c'est un risque / un bug

C'est en réalité le comportement **voulu** et documenté (`mod.rs:5-8` : « stops overflowing the stack »). Mais il faut le reconnaître comme un **changement de comportement observable** pour un programme déjà incorrect (récursion non terminante) : l'original crashe par `SIGSEGV`/stack overflow (sortie observable, code de retour anormal, message OS) ; le réécrit *boucle pour toujours* (hang, jamais de sortie). Un test/CI qui s'appuyait sur « ce programme crashe » verra désormais un timeout. Ce n'est pas iso-sémantique au sens strict (deux comportements de non-terminaison distincts), même si les deux programmes sont « cassés ».

### Correction / durcissement proposé

Aucune correction de code nécessaire si c'est assumé (c'est l'objet même de la TRE). **Durcissement = documentation** : ajouter au `//!` une phrase intemporelle actant que pour une récursion sans cas de base, la TRE transforme un stack-overflow en boucle infinie (les deux non-terminants ; la sémantique d'arrêt « ne s'arrête pas » est préservée, la *manifestation* change). Cela évite qu'un futur lecteur prenne ce hang pour une régression introduite par la passe.

**Sévérité : S4** (informationnel ; comportement intentionnel à documenter).

---

## Finding 5 — Sain : ce qui a été vérifié et tient

Pour éviter une « correction » destructrice, voici les points audités et jugés **corrects** :

- **`monotonic_break` ordre des effets sur l'itération de bascule** : sur l'itération qui passe `flag` de `false`→`true`, l'original exécute le `then_block` en entier (`!flag` vrai à l'entrée) ; le réécrit teste `if (flag) break` (flag encore `false` à l'entrée → pas de break) puis exécute les `then.stmts`. Identique. Les itérations suivantes : original = no-op ; réécrit = break. Les variables gardent leur dernière valeur. **Sound** (sous réserve du Finding 1).
- **`monotonic_break` récursion post-ordre** (`mod.rs:111-115`) : les `for-of` imbriqués (y/x/iter de Mandelbrot) sont réécrits de l'intérieur vers l'extérieur via le walk canonique ; après réécriture d'un corps, l'`if` n'est plus seul donc pas de double-traitement. Correct.
- **`monotonic_break` AddrOf / Compound** : `&flag` et `flag |= …` sont correctement mis en `forbidden` (`pattern.rs:64-75`). Un `bool` ne peut pas être `IncDec`. Correct.
- **`monotonic_break` Spawn inline** (`HirExprKind::Spawn(Box<HirExpr>)`) : étant inline, il **est** parcouru par le walk → une mutation de `flag` dans un `spawn` est vue. Correct (contraste avec Lambda, Finding 2).
- **`self_tail_call` mise à jour simultanée** : `emit_continue_seq` (`rewrite.rs:211-225`) évalue chaque nouvel argument dans un temp *avant* tout commit, lisant les anciennes valeurs des shadows — `fact(n-1, acc*n)` reste correct (pas d'écrasement croisé). Correct.
- **`self_tail_call` swap Param→shadow** (`ParamSwap`, `rewrite.rs:276-296`) : couvre lectures (`visit_expr`) **et** écritures (`visit_lvalue`, `HirLValue::Param`). Correct.
- **`self_tail_call` allocation des ids de locaux** : `prepare_shadows` pousse les shadows dans `f.locals` *avant* que `Tre::fresh_local` ne calcule `next_local_id` → pas de collision d'id (`mod.rs:142-150` puis `rewrite.rs:47-57`). Correct.
- **`self_tail_call` non-réécriture sous loop/try/synchronized/defer/block** : `expand_stmt` (`rewrite.rs:100-135`) ne descend que dans `If` ; tout le reste est ré-émis verbatim, donc un tail-self-call dans un `try` reste un appel réel (sa finalisation n'est pas court-circuitée). `count_in_stmt` (`mod.rs:187-233`) miroir exact. Correct et bien gardé.
- **Exhaustivité des matchs** : `count_in_stmt`, `expand_stmt`, `expand_else_if` énumèrent **tous** les `HirStmtKind` sans bras `_` (CONV-003) — un nouveau variant casse la compilation. Excellent.
- **Pas de `unwrap`/`panic` en prod** : les deux passes utilisent `let-else` + retour défensif (`rewrite.rs:20-27` monotonic, `is_eligible` early-return). `Span::Inherited{StrengthReduce}`, jamais `Span::dummy` (CONV-024). `..HirLocal::default()` / `..Default::default()` respectés (CONV-026). Conforme.

---

## Finding 6 — Lacunes de tests (CONV-032/033)

### Le fait

- **`monotonic_break/rewrite.rs` n'a aucun test** : `rewrite_body_with_break` et `build_break_check` ne sont jamais exercés. Tous les tests de `mod.rs` (lignes 191-277) testent *la détection* (`detect_monotonic_flag_pattern`), jamais la *mutation*. La forme de sortie (`[If(flag,[Break]), …then.stmts]`, hoisting de `then_block.result`) n'est validée par rien.
- **Aucun test du trou Finding 1** : pas de cas « le flag reçoit une valeur dynamique » (qui devrait, après correction, retomber sur `None`).
- **`monotonic_break` : pas de test du chemin `Expression(If)`** ni du `body.result.is_some()` rejeté.
- **`self_tail_call` : pas de cas d'erreur structurel** pour `count_rewritable == 0` aboutissant explicitement à un no-op (le test `test_tre_skips_non_self_recursive` couvre la cible distincte, mais pas « self-call non-tail uniquement »), ni pour le rejet `is_async`, ni pour la non-réécriture sous `try`/`while` (cas le plus délicat de la passe — non testé alors qu'il est la garde de sûreté centrale).
- **`self_tail_call` : pas de test de la mise à jour simultanée** sur un cas où l'ordre naïf casserait (ex. `swap(a, b) → self(b, a)`), qui est précisément la raison d'être de `emit_continue_seq`.

### Pourquoi c'est un risque

Les invariants de sûreté les plus subtils (non-réécriture sous `try`, simultanéité des updates, forme de sortie de la réécriture) sont **non couverts**. Une régression future y passerait inaperçue jusqu'au binaire.

### Correction proposée

Ajouter, en respectant `test_<unit>_<scenario>_<expected>` :
- `test_rewrite_monotonic_produces_break_then_hoisted_stmts` (sortie de `rewrite_body_with_break`).
- `test_detect_monotonic_rejects_flag_assigned_dynamic_value` (garde Finding 1).
- `test_detect_monotonic_rejects_then_block_with_result` (garde Finding 3).
- `test_tre_does_not_rewrite_self_call_inside_try` et `..._inside_while` (sûreté centrale).
- `test_tre_simultaneous_update_swap` (`self(b, a)`).

**Sévérité : S3** (dette de test sur les invariants de sûreté).

---

## Finding 7 — Micro-durcissements / dette mineure

- **`monotonic_break/pattern.rs:89-101`** : la structure `if … else { let-else … }` avec un `return None` final inatteignable-en-apparence est correcte mais peu lisible. Le `let HirStmtKind::Expression(_) = … else { … return …; }; None` se lit mieux en `match` à deux bras explicites (`Expression(_) => None`, `If(if_stmt) => detect_from_if_stmt(...)`, `_ => None`). Iso-sémantique, lisibilité. **S4.**
- **`self_tail_call/mod.rs:136` (saturating_add)** : `next.saturating_add(1)` pour les ids de shadow peut théoriquement faire collisionner deux shadows à `u32::MAX`. Documenté « unreachable for real programs » côté `next_local_id`, mais ici la saturation est silencieuse au lieu d'un retour défensif. Conforme à l'existant ; **S4** purement informationnel.
- Aucune chaîne hardcodée problématique (les `"tre.tmp"` / `"tre.{name}"` sont des noms de debug-local internes, pas des messages utilisateur ni des symboles ABI/labels — hors périmètre CONV-005..009). Sain.
- `//!` de module présents et de qualité sur les 5 fichiers ; doc sur les `pub(super)`. Conforme CONV-030.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Régression corr. |
|---|---------|---------------|----------|------------------|
| 1 | Affectation dynamique du flag non interdite → break prématuré (sémantique d'arrêt) | `monotonic_break/pattern.rs:55-61` | **S2** | faible |
| 2 | Garde monotonie ne scanne pas les corps de lambda (latent, capture rejetée aujourd'hui) | `monotonic_break/pattern.rs:53-79` ; `mod.rs:96` | S3 | faible |
| 6 | Lacunes de tests sur invariants de sûreté (rewrite, try/while non-réécrit, update simultané) | `monotonic_break/rewrite.rs` (0 test) ; `self_tail_call/rewrite.rs` | S3 | nulle |
| 3 | `then_block.result` hoisté sans garde / asymétrie détection-réécriture | `monotonic_break/rewrite.rs:37` ; `pattern.rs:89` | S4 | faible |
| 4 | TRE : stack-overflow → boucle infinie pour récursion sans cas de base (à documenter) | `self_tail_call/mod.rs:78` ; `rewrite.rs:93-99` | S4 | nulle |
| 7 | Micro-durcissements (lisibilité match, saturating_add) | `pattern.rs:89-101` ; `self_tail_call/mod.rs:136` | S4 | nulle |
| 5 | Points audités et **sains** (à ne pas « corriger ») | — | — | — |

**Recommandation d'action** : traiter en priorité **Finding 1** (seul vrai miscompile de sémantique d'arrêt, correction triviale d'une ligne), accompagné des tests de garde du **Finding 6**. Les autres sont du durcissement/documentation à coût quasi nul.
