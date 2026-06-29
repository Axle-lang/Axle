# Sema — Flow, Definite-Assignment & Closeable Checks Audit

**Date:** 2026-06-29

**Scope:**
- `crates/axle_sema/src/hir_checks/flow/definite_assignment.rs` (625 L total)
- `crates/axle_sema/src/hir_checks/flow/reachable_return.rs` (403 L total)
- `crates/axle_sema/src/hir_checks/flow/mod.rs` (120 L total)
- `crates/axle_sema/src/hir_checks/closeable_check.rs` (522 L total)

**Contexte lu en plus :** `axle_hir::control_flow` (`block_terminates` / `stmt_terminates` / `body_can_break`), `axle_hir::visitor::visit` (`walk_hir_stmt` / `walk_hir_expr`), `axle_hir::stmt` (`HirStmtKind`), docs `sema/checks/flow-reachability.md`, `sema/checks/closeable.md`, `memory/ownership/flow-lattice.md`.

---

## Résumé

| Sévérité | Compte | Nature |
|---|---|---|
| **S1** (crash / mémoire / uninit / miscompile) | **2** | F1, F2 — l'analyse de definite-assignment sur-approxime le set `assigned` à travers des constructions à exécution conditionnelle (catch d'un `try`, RHS de `&&`/`\|\|`/`??`) → **faux négatif sur une lecture non-initialisée** |
| **S2** (logique / archi) | **4** | F3 (faux positif `break`/`continue` en branche), F4 (skip `defer` masque une lecture uninit), F5 (les bras `_ =>` dans `impl HirVisit` annulent la garantie d'exhaustivité), F6 (exclusion address-taken incomplète — *à confirmer*) |
| **S3** (convention / dette / taille) | **2** | F7 (le « trop long » est faux : production-only sous le cap CONV-017), F8 (`HashMap<u32, …>` au lieu de `LocalId`) |
| **S4** (nommage / idiome) | **1** | F9 (`define_or_descend` = alias direct de `visit_assign_target`) |

**Verdict global :** la passe `reachable_return` et le module partagé `axle_hir::control_flow` sont **sains et exemplaires** (exhaustivité sans wildcard, partage anti-drift codegen↔sema). En revanche `definite_assignment` — qui est exactement la passe censée empêcher une **lecture de mémoire non-initialisée** — repose sur deux bras `_ =>` qui délèguent au walk linéaire par défaut des constructions dont l'exécution est conditionnelle. Le walk linéaire **fusionne (union) les affectations** au lieu de les **joindre (intersection)**, ce qui sur-approxime « définitivement assigné » et **rate des lectures uninit (E0010)**. C'est précisément la direction dangereuse pour cette passe.

> Rappel du contrat de la passe (doc-module, lignes 14-35) : « fires only on a read that is uninitialised on **every** path ». Un faux **positif** rejette du code valide (gênant) ; un faux **négatif** laisse passer une lecture uninit → ICE codegen sur un local `Direct` *ou* lecture d'une alloca non-initialisée. C'est ce second cas qui est ouvert.

---

## Findings

### [S1-F1] `definite_assignment.rs:293` — `TryCatch` délégué au walk linéaire → faux négatif uninit sur le chemin `catch`

`DefiniteAssignment::visit_stmt` énumère explicitement `VariableDecl`, `If`, `While`, `DoWhile`, `ForLoop`, `ForOf`, `Defer`, puis termine par :

```rust
// definite_assignment.rs:293
_ => axle_hir::visitor::walk_hir_stmt(self, stmt),
```

`HirStmtKind::TryCatch` tombe dans ce bras. Le walk par défaut (`visit/visit.rs:162-170`) visite **séquentiellement** `try_block`, puis chaque `catch.body`, puis `finally` — en **filant `self.assigned` tout droit, sans `run_branch`/`join`**. Conséquence : une affectation faite dans le `try` est traitée comme **définitive** alors qu'un `throw` peut survenir avant elle, et le bras `catch` part de l'état post-`try` au lieu de l'état pré-`try`.

Programme illustratif (valide à parser/lower, dangereux) :

```axle
fn f() : i32 {
    let x : i32;                 // bare, trackable (Direct candidate)
    try {
        x = may_throw();         // peut lancer AVANT d'assigner x
    } catch (e : Error) {
        // x non assigné ici
    }
    return x;                    // LECTURE UNINIT sur le chemin catch
}
```

Déroulé de la passe : le walk linéaire entre dans `try`, voit `Assign(x)` → `mark_assigned(x)` ; visite le `catch` (rien) ; ressort avec `x ∈ assigned`. Le `return x` n'est **pas** signalé. Sur le chemin `catch` (ou si `may_throw` lance avant l'affectation), `x` est lu non-initialisé.

**Impact :** faux négatif E0010. Si `slot_class` a réduit `x` en `Direct`, codegen ICE (`internal_err` « must have an initialiser ») — la passe ne joue plus son rôle de garde. Si `x` garde une alloca (affectation conditionnelle), **lecture d'une pile non-initialisée** = valeur indéterminée propagée dans le binaire. Aucune autre passe ne couvre ce trou : la flow-lattice d'ownership (`ownership/flow`) suit les *moves*, pas la definite-assignment des scalaires uninit.

**Sémantique correcte (definite-assignment à la Java/C#) :** après `try { B } catch C1 … finally F`, un local est définitivement assigné ssi : assigné en fin de `F` (si présent et n'exit pas), **ou** (assigné en fin de `try` **ET** assigné en fin de chaque `catch`), chaque `catch` partant de l'état **pré-`try`** (le `throw` peut précéder toute affectation du `try`).

**FIX :** ajouter un bras `HirStmtKind::TryCatch(tc)` explicite dans `visit_stmt`. Chaque `catch` est joué via `run_branch` à partir de l'état **pré-`try`** (pas l'état post-`try`) ; le `finally` est filé tout droit ensuite (il s'exécute sur tous les chemins). Les survivants pour le `join` : `try`-state (si `try` n'exit pas), chaque `catch`-state (si le catch n'exit pas), filtrés par `block_terminates`. Conservativement plus simple et **sûr** : ne *jamais* faire survivre les affectations du `try` au-delà du `try-catch` (les retirer du `join`) — un faux positif éventuel reste la direction sûre.

---

### [S1-F2] `definite_assignment.rs:339` — opérateurs court-circuit (`&&` / `||` / `??`) délégués au walk linéaire → faux négatif uninit sur le RHS conditionnel

Même mécanisme côté `visit_expr` :

```rust
// definite_assignment.rs:339
_ => walk_hir_expr(self, expr),
```

L'affectation étant une **expression** (`HirExprKind::Assign`), un RHS court-circuité peut contenir une affectation **conditionnelle**. Or `walk_hir_expr` (`visit/visit.rs`) visite les deux opérandes de `LogicBinary` (`&&`/`||`, lignes 250-253) et de `NullCoalesce` (`??`, lignes 262-265) **tout droit**, sans modéliser le court-circuit :

```axle
fn f(a : bool) : i32 {
    let x : i32;
    let _ = a && ((x = compute()) > 0);   // x assigné SEULEMENT si a == true
    return x;                              // LECTURE UNINIT si a == false
}
```

`Ternary` (lignes 313-318) et `Match` (lignes 319-336) sont, eux, correctement traités par des bras dédiés avec `run_branch`/`join` — ce qui prouve que le besoin était connu mais que les **trois** autres positions conditionnelles (`&&`, `||`, `??`) ont été oubliées.

**Impact :** identique à F1 — faux négatif E0010, donc ICE codegen ou lecture uninit selon le `slot_class`. Plus difficile à déclencher (affectation dans un RHS court-circuit est moins idiomatique) mais sémantiquement aussi non-sain.

**FIX :** ajouter des bras explicites `HirExprKind::LogicBinary(b)` et `HirExprKind::NullCoalesce(nc)` : visiter le LHS tout droit (toujours évalué), puis le RHS via `run_branch` (sa post-état ne survit **que** par `join` avec « LHS court-circuité, RHS non évalué » = état pré-RHS). Pour `&&`/`||` : survivants = `{état_pré_RHS, état_post_RHS}` → intersection. Pour `??` : idem (RHS évalué seulement si LHS null).

---

### [S2-F3] `definite_assignment.rs:219,224-236` — `break` / `continue` en fin de bras non retirés du `join` → faux positif E0010

Le `join` d'un `if` retire un bras qui « exit the scope » via `block_terminates(...) == true`. Or `block_terminates` / `stmt_terminates` (doc-module `control_flow.rs:17-20`) **excluent volontairement** `break` et `continue` (« they leave the enclosing loop, not the function »). Pour la **definite-assignment**, un bras qui se termine par `break`/`continue` **quitte pourtant le point de jonction** (il saute ailleurs) et ne devrait pas contraindre le `join`.

```axle
fn f() : i32 {
    let x : i32;
    for (;;) {
        if (cond) { x = 1; } else { continue; }  // else ne rejoint jamais le code d'après
        return x;                                 // x EST assigné ici (seul le then mène ici)
    }
}
```

`then_div = block_terminates(then, false) = false` → survivant **avec** `x`. `else` : `continue` → `block_terminates(else, false) = false` → survivant **sans** `x`. `join` → intersection → `x` retiré → **E0010 spurious** sur un `return x` pourtant sain.

**Impact :** faux positif (rejette du code valide). Pas de risque mémoire, mais casse la conformité du langage. *À confirmer* via un sample (probablement absent du corpus, donc latent).

**FIX :** introduire un prédicat `arm_leaves_join(block)` = `block_terminates(block, false) || block_se_termine_par_break_ou_continue`. La détection break/continue de fin de bras peut réutiliser la logique de `stmt_can_break` (déjà dans `control_flow.rs`, mais étendue à `continue`) — ou un petit helper local. Ne pas réutiliser tel quel `body_can_break` (qui cherche un break *n'importe où*, pas en *terminaison*).

---

### [S2-F4] `definite_assignment.rs:289` — `Defer(_) => {}` saute entièrement le corps différé → lecture uninit non vérifiée

```rust
// definite_assignment.rs:289
HirStmtKind::Defer(_) => {}
```

Le commentaire (lignes 282-288) justifie le skip par « a missed diagnostic is the safe direction ». **Faux pour une lecture :** une lecture d'un local jamais assigné qui n'apparaît **que** dans un corps `defer` n'est jamais vue par la passe.

```axle
fn f() {
    let x : i32;
    defer { print(x); }   // seule lecture de x ; jamais assigné ailleurs
}                          // au scope-exit, x est toujours uninit
```

`x` est `tracked` (bare decl, non address-taken), mais sa seule lecture est dans le `defer` skippé → aucun E0010 → codegen voit un `Direct` uninit → ICE (ou lecture alloca uninit). Le skip **convertit un diagnostic propre en ICE**, soit exactement ce que la passe existe pour éviter.

**Impact :** faux négatif étroit (lecture uniquement-dans-defer d'un local jamais assigné). Narrow mais réel.

**FIX :** visiter le corps du `defer` pour les **lectures** uniquement, sur une *copie* de l'état au point d'enregistrement (`run_branch` jeté), sans laisser ses affectations survivre. Cela attrape la lecture uninit sans introduire de faux positif lié à l'ordre d'exécution exit-time décrit par le commentaire.

---

### [S2-F5] `definite_assignment.rs:293,339` — les bras `_ =>` dans un `impl HirVisit` neutralisent la garantie d'exhaustivité du dépôt (CONV-003/028)

Les watchdogs `check_no_hir_stmt_walk_wildcard.sh` / `check_no_manual_full_hir_walk.sh` **exemptent** les walks à l'intérieur d'un `impl HirVisit*`. `DefiniteAssignment::visit_stmt`/`visit_expr` sont dans un `impl HirVisit` → leurs `_ =>` passent les gardes. Mais ici le wildcard ne fait pas que déléguer la *descente* : il **délègue la décision sémantique de flux** (join vs union) au walk linéaire. Résultat :
1. il masque déjà des variants **existants** mal traités (F1 `TryCatch`, F2 `LogicBinary`/`NullCoalesce`) ;
2. tout **futur** `HirStmtKind`/`HirExprKind` à exécution conditionnelle (ex. un `Switch`, un `let-else`) recevra silencieusement le traitement linéaire non-sain — aucune erreur de compilation pour forcer la décision.

C'est le contre-exemple parfait de l'esprit CONV-003/028 : l'exhaustivité « fait du compilateur le gardien », sauf que l'`impl HirVisit` exemptant le wildcard, le gardien est désactivé exactement là où le flux est sensible.

Contraste positif : `axle_hir::control_flow::stmt_terminates` / `stmt_can_break` / `expr_can_break` énumèrent **tous** les variants sans wildcard (commentaires explicites lignes 94-96, 153-156, 199) — un nouveau variant casse la compilation. C'est le modèle à suivre.

**FIX :** remplacer les deux `_ =>` par une énumération exhaustive. Les variants réellement « straight-line » (literals, `Free`, drops, `Block`, `Synchronized`, `TryResources`, `SuperCall`, `ArrayFill/Copy`, etc.) peuvent partager un bras groupé `… => walk_hir_stmt(self, stmt)`, mais **nommés**, de sorte qu'un nouveau variant force une revue. Les variants conditionnels (`TryCatch`, `LogicBinary`, `NullCoalesce`) reçoivent leur bras dédié (F1/F2).

---

### [S2-F6] `definite_assignment.rs:67-81,121-134` — exclusion « address-taken » limitée à `AddrOf(Local)` (*à confirmer*)

`AddrTakenScan` ne retire du tracking que les locaux apparaissant sous `HirExprKind::AddrOf(Local(id))`. Le grep dans `hir_builder/expr/dispatch/calls/*` ne montre **aucune** génération d'`AddrOf` ni de coercion `by_ref` au site d'appel : `AddrOf` n'est émis que pour le `&x` explicite (`access_grp/pointer_ops.rs`) et le spawn (`concurrency.rs`). Si le passage d'un scalaire à un paramètre `mut`/`borrowed` initialise le local *sans* nœud `AddrOf` visible, alors un local initialisé « par référence sortante » resterait `tracked`, son écriture ne serait jamais vue, et un `read` ultérieur lèverait un **E0010 faux positif**.

Je n'ai pas pu confirmer que la surface langage autorise un scalaire `let x : i32;` initialisé via un paramètre `mut` (Axle réserve surtout `mut`/`borrowed` aux types objets/heap, qui ne sont pas `fits_in_ssa_value` et donc déjà hors tracking). **À confirmer** : si la surface l'autorise, c'est un faux positif ; si elle ne l'autorise pas, ce point est sans objet.

**FIX (si confirmé) :** étendre `AddrTakenScan` à toute prise d'adresse implicite (passage par référence `mut`/`borrowed`), ou — plus robuste — n'autoriser le tracking que pour les locaux dont sema a *prouvé* l'absence d'aliasing (réutiliser le résultat de l'escape analysis plutôt qu'un scan `AddrOf` ad hoc).

---

### [S3-F7] Taille des fichiers — le « trop long » du périmètre est mesuré sur le total, pas sur le code de production

CONV-017 cape **450 lignes de production** (hors `mod tests` inline). Mesures réelles :

| Fichier | Total | `#[cfg(test)]` à | Production ≈ | Verdict CONV-017 |
|---|---|---|---|---|
| `definite_assignment.rs` | 625 | L368 | **~367** | ✅ sous le cap |
| `closeable_check.rs` | 522 | L223 | **~222** | ✅ largement sous |
| `reachable_return.rs` | 403 | L34 | **~33** | ✅ trivial |
| `flow/mod.rs` | 120 | L61 | **~60** | ✅ |

**Conclusion : aucun découpage n'est requis par CONV-017.** Le ratio test/prod élevé (notamment reachable_return : 33 prod / 370 test) est sain pour une passe de flux. Forcer un split mécanique sur le total nuirait à la lisibilité (la passe definite-assignment est une seule responsabilité cohérente : un dataflow forward). Si un découpage est tout de même souhaité pour `definite_assignment.rs`, l'axe naturel serait d'extraire les scans pré-passe (`UninitDeclScan` + `AddrTakenScan` + `collect_tracked`/`is_trackable_ty`) dans `flow/definite_assignment/collect.rs` et de garder le dataflow dans `mod.rs` — mais **uniquement** en accompagnant les fixes F1/F2 (sinon c'est déplacer du code non-sain).

---

### [S3-F8] `closeable_check.rs:85,137,151,…` — `HashMap<u32, …>` / `HashSet<u32>` au lieu du newtype `LocalId` (CONV-016)

```rust
let mut tracked: HashMap<u32, Tracked> = HashMap::new();   // L85
closed: std::collections::HashSet<u32>,                    // L137
fn receiver_local_id(expr: &HirExpr) -> Option<u32>        // L123
```

Les clés sont des `u32` bruts (`l.id.0`, `id.0`). CONV-016 impose les newtypes d'ID en signature pour empêcher un swap `TypeId`↔`LocalId`. Ici le risque est faible (le `u32` ne voisine pas d'autre id), mais la convention est claire et `definite_assignment.rs` fait correctement l'inverse (`HashSet<LocalId>`, `HashMap<LocalId, String>`). Incohérence interne au périmètre.

**FIX :** typer `tracked: HashMap<LocalId, Tracked>`, `closed: HashSet<LocalId>`, `receiver_local_id(...) -> Option<LocalId>`. `LocalId` dérive déjà `Hash`/`Eq` (utilisé dans definite_assignment).

---

### [S4-F9] `definite_assignment.rs:363-365` — `define_or_descend` est un alias direct de `visit_assign_target`

```rust
fn define_or_descend(&mut self, target: &HirLValue) {
    self.visit_assign_target(target)
}
```

Le corps est strictement un passe-plat. Les deux call-sites (`Compound` L311, `IncDec` L312) pourraient appeler `visit_assign_target` directement. Le doc-comment apporte une intention (compound/inc-dec « définissent » le local), mais ne justifie pas une seconde fonction au comportement identique.

**FIX :** soit inliner les call-sites sur `visit_assign_target`, soit — mieux — documenter sur `visit_assign_target` que « définir » et « cible d'assignation » sont la même opération et supprimer l'alias. (Voir aussi Doublons §D2.)

---

## Doublons

- **D1 — prédicat « type qui porte une valeur » dupliqué.** `mod.rs:57` `is_non_unit` = `!matches!(ty, Unit | Error)` et `definite_assignment.rs:100` `is_trackable_ty` = `!matches!(ty, Unit | Error) && ty.fits_in_ssa_value()` réimplémentent le même cœur `Unit | Error`. Le commentaire de `is_non_unit` (mod.rs:50-56) signale que `bool_condition` et `match_expr` appliquent **le même** court-circuit `Error`. → Candidat à un helper unique côté `axle_hir` : `HirType::demands_value(&self) -> bool` (ou `is_value_type`). Voir Centralisation §C1.

- **D2 — `define_or_descend` ≡ `visit_assign_target`** (cf. S4-F9). Duplication par indirection, pas par copie.

- **D3 — trois moteurs de flux hand-rolled coexistent.** `definite_assignment` (join = intersection manuelle, `join()` L191-202), `closeable_check` (scan structurel sans flux), et `ownership/flow` (vraie lattice `meet`, doc `flow-lattice.md`). La doc closeable (`flow-lattice.md:21-24`) reconnaît explicitement que la branch-awareness « could be extended once a real-world false-positive is observed » via `ownership::flow`. Ce n'est pas une duplication littérale, mais une **dispersion** de la logique « dataflow sur les locaux » sur trois implémentations indépendantes — chacune avec son propre traitement (ou non-traitement) des branches, d'où les trous F1-F4. Piste de consolidation (thème du sprint) : un mini-framework de forward-dataflow partagé (état clonable + `run_branch` + `meet`) dont definite-assignment serait le premier client, supprimant le risque de re-rouler un walk non-sain par construction.

---

## Fichiers trop longs / découpage

Voir **S3-F7** : **aucun fichier du périmètre ne dépasse le cap CONV-017 en lignes de production** (definite_assignment ~367, closeable ~222, reachable_return ~33, mod.rs ~60). Les totaux cités dans le brief (625 / 522 / 403) incluent les `mod tests` inline, que CONV-017 exclut explicitement.

- **Pas de split obligatoire.**
- Découpage *optionnel* de `definite_assignment.rs` (≈367 prod) **seulement couplé aux fixes** : extraire `flow/definite_assignment/collect.rs` (`UninitDeclScan`, `AddrTakenScan`, `collect_tracked`, `is_trackable_ty`) et garder le dataflow dans le module parent. À ne pas faire à froid : déplacer du code porteur de F1/F2 sans les corriger ne ferait que masquer la dette.
- `reachable_return.rs` (~33 prod, ~370 test) : ratio sain, ne pas toucher.

---

## Centralisation / SSOT

- **C1 — `HirType::demands_value()` à centraliser.** Le motif `!matches!(ty, Unit | Error)` (± `fits_in_ssa_value`) est ré-écrit dans `mod.rs::is_non_unit`, `definite_assignment::is_trackable_ty`, et (d'après les commentaires) `bool_condition` / `match_expr`. → un seul prédicat sur `axle_hir::HirType` supprimerait le drift et clarifierait l'intention (« ce type exige/porte une valeur runtime »). Faible coût, fort anti-drift.

- **C2 — `block_terminates` / `stmt_terminates` : exemplaire, à préserver.** Le partage `axle_sema::flow::reachable_return` ↔ `axle_sema::hir_passes::drop_insertion` via `axle_hir::control_flow` (param `tail_is_exit`) est exactement le bon modèle SSOT (doc-module `control_flow.rs:1-20`). Le `tail_is_exit` distingue proprement les deux sémantiques sans dupliquer le walk. **Ne pas régresser** : si F3 introduit une notion « bras quitte le join via break/continue », elle doit vivre à côté de `stmt_can_break` dans `control_flow.rs`, pas être ré-implémentée dans `definite_assignment`.

- **C3 — messages/codes : conformes.** E0001/E0009/E0010/E0511 passent par les factories `SemanticError::*` (`missing_return`, `use_of_uninitialized_local`, `closeable_not_closed`) — pas de `format!` inline, pas de littéral de code en dur. Aucune dérive SSOT côté diagnostics dans le périmètre. ✓

- **C4 — `CLOSEABLE_TRAIT_NAME` / `LLVM_SEP` / `llvm_name`** sont tirés de `axle_hir::naming` (closeable_check.rs:36,187,189). ✓ Le matching `method_name_is` (L187-198) est soigné (segment exact après `LLVM_SEP`, fallback legacy `_` documenté) et testé (`..._unrelated_close_suffix_method_still_leaks`). ✓

---

## Synthèse priorisée

| # | Sév. | Fichier:ligne | Problème | Fix |
|---|---|---|---|---|
| **F1** | **S1** | `definite_assignment.rs:293` | `TryCatch` dans le bras `_` → affectations du `try` sur-approximées → **lecture uninit non détectée sur le chemin `catch`** | Bras `TryCatch` dédié ; `catch` joué depuis l'état pré-`try` ; ne pas faire survivre les affectations du `try` au `join` |
| **F2** | **S1** | `definite_assignment.rs:339` | `&&` / `\|\|` / `??` dans le bras `_` → RHS court-circuité traité comme inconditionnel → **lecture uninit non détectée** | Bras `LogicBinary` / `NullCoalesce` ; RHS via `run_branch` + `join` avec l'état « RHS non évalué » |
| **F5** | **S2** | `definite_assignment.rs:293,339` | les `_ =>` dans `impl HirVisit` désactivent l'exhaustivité (cause-racine de F1/F2 et de tout futur variant) | énumérer tous les variants (modèle `control_flow.rs`) ; bras groupé *nommé* pour le straight-line |
| **F3** | **S2** | `definite_assignment.rs:219,224-236` | bras finissant par `break`/`continue` gardés dans le `join` → **E0010 faux positif** (*à confirmer* par sample) | prédicat `arm_leaves_join` = terminate **ou** break/continue terminal (à placer près de `stmt_can_break`) |
| **F4** | **S2** | `definite_assignment.rs:289` | `Defer(_) => {}` saute le corps → lecture uninit uniquement-dans-defer ratée | visiter le `defer` en lecture seule sur copie d'état jetée |
| **F6** | **S2** | `definite_assignment.rs:67-81` | exclusion address-taken limitée à `AddrOf(Local)` ; passage `mut`/`borrowed` n'émet pas d'`AddrOf` → **E0010 faux positif** possible (*à confirmer* : surface langage) | étendre le scan à la prise d'adresse implicite, ou s'appuyer sur l'escape analysis |
| **F8** | **S3** | `closeable_check.rs:85,137,123` | clés `u32` brutes au lieu de `LocalId` (CONV-016) | typer en `LocalId` |
| **F7** | **S3** | (périmètre) | « trop long » mesuré sur le total ; production-only sous le cap | aucun split requis ; découpage optionnel *seulement* couplé aux fixes |
| **F9** | **S4** | `definite_assignment.rs:363-365` | `define_or_descend` = alias passe-plat de `visit_assign_target` | inliner ou fusionner |

**Action recommandée :** traiter **F1 + F2 + F5 ensemble** (même cause-racine : remplacer les deux wildcards par une énumération exhaustive, avec bras dédiés pour les constructions conditionnelles). Ajouter au passage des samples `compile_fail` pour la lecture uninit via `try/catch` et via `&&`-RHS, et un `compile_pass` pour le `if {assign} else {continue}` (F3) — le corpus est le contrat exécutable (CONV-034) et ces cas ne semblent pas couverts aujourd'hui, ce qui explique que les trous soient restés latents. `reachable_return.rs` et `axle_hir::control_flow` sont sains et servent de modèle d'exhaustivité.
