# Codegen bugs — Match & contrôle

**Date:** 2026-06-29
**Lens:** Deep bug hunt sur le lowering des `match`-expr et du contrôle de flux
(`if`/`else`, `break`/`continue`, diamants valeur `?:` / `??`, terminaison de
bloc). Focale : *chaque basic block termine exactement une fois* (pas de
terminateur manquant ni double), unification de largeur des bras (coercion
merge-alloca vs jumeau `null_coalesce`), sélection phi/alloca, bras `default`,
merge de valeur if/else, blocs cibles `break`/`continue`, gestion de
`unreachable`. IR/mémoire : CFG malformé, store de mauvaise largeur.

Périmètre lu :
`crates/axle_codegen/src/hir_codegen/expr/{match_expr.rs,control.rs,diamond.rs}`,
`stmt/{if_stmt.rs,break_continue.rs}`, `termination.rs`, doc
`.claude/docs/codegen/lowering/control-flow.md`.
Aucune modification de code. Citations `fichier:ligne` sur l'arbre courant
(`feat/type-system-refonte`). Les points non vérifiables sans ouvrir
hors-périmètre sont marqués **(à confirmer)**.

---

## Résumé

Le contrôle de flux a trois implémentations distinctes du *merge de valeur* :

| Site | Mécanisme de merge | Coercion avant merge |
|---|---|---|
| `match_expr` (N bras) | alloca + `store`/`load` | **aucune** |
| `lower_diamond` / ternaire / `if`-expr (2 voies) | `phi` via `diamond.rs` | `coerce_nullable_boundary` (nullable seulement) + garde de type-mismatch |
| `null_coalesce` (`??`) | `phi` inline | `coerce_numeric` (largeur) + nullable inline |

C'est cette divergence qui porte les deux trouvailles les plus sérieuses :
`match_expr` est le **seul** des trois à ne faire **ni** coercion de largeur
numérique (que fait `null_coalesce`), **ni** lift nullable `{i1,T}` (que fait le
diamant), **ni** garde de type-mismatch (que fait `both_branches_phi`). Il
`store` la valeur brute du bras dans une alloca typée `result_ty` — store de
mauvaise largeur / IR rejeté dès que les bras n'ont pas tous exactement le type
LLVM de `result_ty`.

Les gardes de terminaison sont globalement solides (`branch_if_live`,
`current_block_is_terminated`), sauf dans `break`/`continue` où **seul** le
résultat des `finally` est testé avant le `br` final — la chaîne
defer/ffi-free/cleanup qui suit n'est pas re-testée, alors que la doc reconnaît
qu'un `defer return;` peut terminer le bloc.

Trouvailles : 2 HIGH (drift sema/codegen → IR malformé), 1 MEDIUM (double
terminateur possible), 4 LOW/edge. Plus 2 responsabilités mal placées et
2 doublons francs (cleanup-chain `break`/`continue` ; merge de valeur tri-câblé).

---

## Findings

### F1 — [HIGH] `match_expr` ne coerce jamais la valeur du bras avant le `store` (drift CONV-001/largeur)

`crates/axle_codegen/src/hir_codegen/expr/match_expr.rs:81-89`

```rust
let body_val = cg.lower_expr(&arm.body)?;
if !cg.current_block_is_terminated() {
    cg.mcg.builder.build_store(merge_alloca, body_val)?;   // ← aucune coercion
    cg.mcg.builder.build_unconditional_branch(merge_bb)?;
}
```

`merge_alloca` est typé `llvm_result_ty = map(result_ty)` (l.24, l.36).
`body_val` a le type **naturel du corps du bras**, jamais ré-aligné sur
`result_ty`. Les deux chemins jumeaux le font, eux :

- `null_coalesce` : `super::numeric::coerce_numeric(cg, rhs_val, result_ty)`
  (`control.rs:89`) — *« LLVM's phi needs both incomings at the exact result
  width, so coerce the fallback here »*.
- diamant/ternaire/`if`-expr : `lower_branch_expr` coerce le bord nullable
  (`diamond.rs:138`) et `both_branches_phi` **rejette** un mismatch de type
  (`diamond.rs:70-75`, `internal_err(diamond_type_mismatch(...))`).

Conséquence : un `match` dont les bras n'ont pas tous **exactement** le type
LLVM de `result_ty` produit un `store` de mauvaise largeur dans l'alloca →
`verify()` rejette la fonction (ou, pire, store tronqué silencieux selon le
backend). Exemple suspect : `result_ty = i64` avec un bras `=> 1` (i32) si sema
n'a pas inséré la widening sur ce bras.

**(à confirmer)** : selon que `axle_sema` unifie déjà tous les corps de bras à
`result_ty` (insertion de cast) le bug est latent (jamais déclenché) ou actif.
Même latent, c'est une **asymétrie défensive** : les deux jumeaux se protègent,
`match` non. Un sample `compile_pass` ciblé (`match` à bras de largeurs mixtes,
résultat affecté à une variable plus large) tranche.

**Fix** : router le merge de `match` par la même coercion que le diamant —
soit un appel `coerce_numeric(cg, body_val, result_ty)` + lift nullable avant le
`store`, soit (mieux, voir Doublon D2) faire passer `match` par un helper de
merge partagé qui porte la coercion une seule fois.

---

### F2 — [HIGH] `match_expr` n'applique pas `coerce_nullable_boundary` : un `match` retournant `T?` stocke des valeurs de type incompatible

`crates/axle_codegen/src/hir_codegen/expr/match_expr.rs:81-87`
vs `crates/axle_codegen/src/hir_codegen/expr/diamond.rs:132-138`

`diamond.rs:132-138` est explicite sur le besoin, et le documente :

```rust
// When the diamond's result is a tagged `Nullable<value-primitive>`,
// each branch value must be lifted into the `{ i1, T }` struct before
// the φ joins them — a bare scalar arm (`… : value`) or the `null`
// literal arm would otherwise disagree with the struct φ type.
let val = crate::hir_codegen::nullable::coerce_nullable_boundary(cg, result_ty, val)?;
```

`match_expr` n'a **aucun** équivalent. Si `result_ty` est un nullable tagué
(`{i1,T}`), `merge_alloca` est `{i1,T}` mais :

- un bras `=> null` produit (a priori) un pointeur null / unité,
- un bras `=> 5` produit un scalaire `T`.

Aucun des deux n'est `{i1,T}` → `build_store` type-mismatch (l.87), IR malformé.
C'est exactement le cas que `coerce_nullable_boundary` existe pour traiter sur le
chemin diamant ; `match` le contourne.

**Reproduction probable** : `let x = match k { 0 => null, _ => 5 };` avec
`x : int?`. **(à confirmer)** via sample, mais la divergence de code entre les
deux sites est concrète et nommée par le commentaire de `diamond.rs`.

**Fix** : insérer `nullable::coerce_nullable_boundary(cg, result_ty, body_val)`
avant le `store` (l.87), exactement comme `lower_branch_expr`.

---

### F3 — [MEDIUM] `break`/`continue` : pas de garde de terminaison après la chaîne defer/ffi-free/cleanup avant le `br` final

`crates/axle_codegen/src/hir_codegen/stmt/break_continue.rs:32-44` (break) et
`:59-72` (continue).

```rust
cg.emit_finallies_above_depth(target.finally_depth)?;
if cg.current_block_is_terminated() {     // ← seule garde
    return Ok(());
}
cg.flush_pending_defers_above_depth(target.defer_depth)?;        // peut terminer ?
cg.emit_owned_ffi_string_frees_above_depth(target.ffi_string_depth)?;
cg.emit_cleanups_above_depth(target.cleanup_depth)?;
if let Some(mark) = target.arena_mark {
    arena_inline::emit_arena_reset_to_mark(cg, mark)?;
}
cg.mcg.builder.build_unconditional_branch(target.break_block)?;  // ← non gardé
```

Seul le résultat de `emit_finallies_above_depth` est testé. Or la doc
`control-flow.md:99-103` et `termination.rs:1-9` posent qu'**un `defer return;`
(ou tout transfert abrupt dans un corps de `defer`/`finally`) laisse le bloc
courant déjà terminé**. La garde existe pour `finally` précisément pour cette
raison (*« A finally that exits abruptly terminates the block and supersedes the
break »*, l.30-31). Par symétrie, un `defer` (ou un cleanup) qui termine le bloc
pendant `flush_pending_defers_above_depth`/`emit_cleanups_above_depth` n'est
**pas** rattrapé : le `build_unconditional_branch` final (l.42 / l.71) ajoute
alors un **second terminateur** → `verify()` rejette.

**(à confirmer)** : si `flush_pending_defers_above_depth` /
`emit_owned_ffi_string_frees_above_depth` / `emit_cleanups_above_depth` se
gardent en interne (no-op quand le bloc est terminé), les helpers eux-mêmes
n'émettent rien d'illégal — **mais** le `br` final, lui, n'est jamais conditionné
et reste le point de double-terminaison. La garde `finally` revient tôt
(`return Ok(())`) justement pour éviter ce `br` ; aucun équivalent après les
defers/cleanups.

**Fix** : remplacer le `build_unconditional_branch` final par
`cg.branch_if_live(target.break_block)?;` (resp. `continue_block`), ou ré-tester
`current_block_is_terminated()` après chaque étape de la chaîne. `branch_if_live`
existe déjà (`termination.rs:49-58`) et est exactement l'outil.

---

### F4 — [LOW / à confirmer] `match_expr` : le bloc `next_bb` terminal doit être scellé par `emit_panic_msg`

`crates/axle_codegen/src/hir_codegen/expr/match_expr.rs:115-119`

Après le dernier bras, le builder est positionné sur le dernier `next_bb` et l'on
émet `call_builder::emit_panic_msg(...)`. Le commentaire (l.106-119) affirme que
ce helper *« aborts via the shared `unreachable` marker »*. Si c'est exact,
`next_bb` est scellé et tout va bien.

**(à confirmer)** : si un chemin de `emit_panic_msg` émettait l'appel **sans**
terminateur (p.ex. parce que la fonction panic n'est pas marquée `noreturn` côté
codegen), `next_bb` resterait non terminé → bloc non scellé rejeté par `verify()`.
À vérifier dans `runtime/call_builder.rs` (hors périmètre). Risque faible mais
c'est le seul terminateur implicite du fichier.

---

### F5 — [LOW / edge] `match_expr` avec zéro bras : load d'une alloca non initialisée

`crates/axle_codegen/src/hir_codegen/expr/match_expr.rs:38-126`

Si `arms` est vide, la boucle `for` ne s'exécute pas : on tombe directement sur
`emit_panic_msg` (dans le bloc *courant*, pas un `next_bb`), puis on se positionne
sur `merge_bb` (l.121) qui n'a **aucun prédécesseur** et on `load` `merge_alloca`
jamais écrite (l.122-125). Le commentaire l.31-35 explique justement qu'aucun
pré-store n'est fait *parce que* le fall-through va vers `unreachable` — hypothèse
qui suppose ≥1 bras. Un `match {}` produirait un `load` d'indéfini suivi du code
appelant dans un `merge_bb` mort.

**(à confirmer)** : un `match` à zéro bras est très probablement rejeté en sema
(exhaustivité / au moins un bras). Si oui, branche morte ; sinon, load d'undef.
Garde peu coûteuse : si `arms.is_empty()`, retourner tôt avec
`internal_err`/`unsupported`.

---

### F6 — [LOW / edge] Diamants : `cond` (resp. `lhs` de `??`) abaissé sans re-test de terminaison

`crates/axle_codegen/src/hir_codegen/expr/control.rs:38` (`??` lhs) et `:123`
(`lower_diamond` cond).

```rust
let c = cg.lower_expr(cond)?.into_int_value();   // control.rs:123
... append_basic_block(...); ...
cg.mcg.builder.build_conditional_branch(c, then_bb, else_bb)?;  // :130-132
```

Si l'expression de condition (resp. `lhs`) est elle-même un bloc-expr qui
early-termine (`return`/`throw`/`break` en position de condition), le bloc courant
est scellé avant le `build_conditional_branch` → second terminateur. Les bras,
eux, sont protégés (`lower_branch_expr` re-teste, `diamond.rs:129`) ; la condition
ne l'est pas.

**(à confirmer)** : une condition qui diverge avant de produire sa valeur `i1`
est sémantiquement absurde et vraisemblablement rejetée/normalisée par sema. Edge
théorique, cohérent avec le fait que `null_coalesce` (l.38) ne garde pas non plus
le `lhs`. À documenter comme invariant d'entrée plutôt qu'à coder, sauf si sema ne
le garantit pas.

---

### F7 — [LOW / à confirmer] Or-pattern avec bindings : les deux branches sont matérialisées inconditionnellement dans le bloc de test

`crates/axle_codegen/src/hir_codegen/expr/match_expr.rs:267-283` (`match_or`)
+ `:152-167` (`Binding`).

`match_or` appelle `pattern_matches` sur **chaque** branche et `or` les `i1`.
Si une branche est (ou contient) un `Binding`, `pattern_matches` exécute
`entry_alloca_init` (l.158-159) — un `store` **inconditionnel** dans le bloc de
test — pour *toutes* les branches, indépendamment de celle qui matche réellement
à l'exécution. La map `cg.state.bindings.locals` finit sur le binding de la
*dernière* branche. Pour un or-pattern liant la même variable
(`E::A(x) | E::B(x) => use(x)`), `x` lirait la valeur de la dernière branche,
quelle que soit celle qui a matché → **miscompile silencieux**.

**(à confirmer)** : les or-patterns porteurs de bindings sont peut-être rejetés
en sema (or-pattern = littéraux/variants sans capture). Si autorisés, le store
inconditionnel est un vrai bug de valeur. Sinon, à verrouiller par un sample
`compile_fail`.

---

## Responsabilités mal placées

### R1 — `match_expr` réimplémente le merge de valeur au lieu de réutiliser `diamond.rs`

`diamond.rs:1-9` se présente comme *« Reusable 2-way control-flow diamond
helpers … available to any other lowering site that needs a value-producing
diamond with proper early-terminator handling »*. La centralisation (coercion
nullable, garde de type-mismatch, gestion du bord mort) y vit. `match_expr` est
N-voies, donc ne peut pas réutiliser tel quel le phi 2-voies — **mais** il
réimplémente le merge par alloca/store **sans** réemprunter la *coercion* (F1) ni
le *lift nullable* (F2) ni la *garde de type* qui sont la vraie valeur ajoutée de
`diamond.rs`. La responsabilité « aligner une valeur de bras sur `result_ty`
avant de la joindre » devrait être un helper unique partagé par les deux
topologies (2-voies phi et N-voies alloca), pas réinventée (en moins complet)
côté match.

### R2 — La coercion « avant merge » est éclatée en trois endroits non coordonnés

- largeur numérique : `control.rs:89` (`coerce_numeric`, `null_coalesce` seul) ;
- lift nullable : `diamond.rs:138` (`coerce_nullable_boundary`, diamant seul) ;
- rien : `match_expr.rs:87`.

Aucun site ne fait *les deux*, et aucun ne sait ce que font les autres. La
décision « à quelle largeur/forme une branche doit-elle arriver au merge » est
une décision de forme : selon le contrat CONV-001 elle gagnerait à être stampée/
normalisée en amont (sema insère la coercion sur chaque corps de bras et chaque
branche de diamant), laissant codegen ne faire qu'un `store`/`phi` homogène.
En l'état, codegen ré-dérive partiellement cette forme, différemment à chaque
site — terreau de drift.

---

## Doublons

### D1 — Chaîne de cleanup `lower_break` ≈ `lower_continue` (copie quasi mot pour mot)

`break_continue.rs:32-44` vs `:59-72` : les deux fonctions exécutent la **même**
séquence (`emit_finallies` → garde → `flush_pending_defers` →
`emit_owned_ffi_string_frees` → `emit_cleanups` → `arena_reset`) puis un
`build_unconditional_branch` ; seule la cible diffère (`break_block` vs
`continue_block`) ainsi que le message d'erreur (`BREAK_OUTSIDE_LOOP` vs
`CONTINUE_OUTSIDE_LOOP`). Un helper unique
`fn emit_loop_exit_cleanup(cg, target, dest: BasicBlock)` supprimerait la
duplication **et** corrigerait F3 en un seul point (le `branch_if_live` final y
serait écrit une fois). Bénéfice double : moins de surface, et le fix de
terminaison ne risque pas de n'être appliqué qu'à une des deux branches.

### D2 — Trois implémentations parallèles du merge de valeur (alloca / phi-helper / phi-inline)

`null_coalesce` (`control.rs:61-107`) **réimplémente à la main** la topologie
diamant (append des deux BB, `build_conditional_branch`, gestion du bord `rhs`
mort via `branch_if_live`, construction du `phi` et choix des incomings)
au lieu de passer par `lower_branch_expr` + `seal_branches_with_phi` de
`diamond.rs`. C'est un diamant asymétrique (le bord `lhs` non-null vient de la
cible *false* de la branche, pas d'un bloc lowering séparé), ce qui justifie en
partie le sur-mesure — mais la portion « bord mort + phi à 1 ou 2 incomings »
(l.99-106) duplique exactement la logique de `seal_branches_with_phi`
(`diamond.rs:45-54`). Avec `match_expr` (alloca) cela fait **trois** câblages du
même concept « joindre des valeurs venant de plusieurs bords, certains morts ».
Une seule abstraction de jointure (paramétrée par la topologie) réduirait le
risque que F1/F2 se reproduisent au prochain site de merge.

---

## Synthèse priorisée

| # | Sév. | Fichier:ligne | Problème | Fix |
|---|---|---|---|---|
| F1 | HIGH | `match_expr.rs:81-89` | aucune coercion de largeur avant `store` merge_alloca (vs `coerce_numeric` de `??`) → store mauvaise largeur / IR rejeté | coercer `body_val` vers `result_ty` avant `store` |
| F2 | HIGH | `match_expr.rs:81-87` vs `diamond.rs:138` | pas de `coerce_nullable_boundary` → `match` vers `T?` stocke des types incompatibles dans `{i1,T}` | appeler `coerce_nullable_boundary` avant `store` |
| F3 | MEDIUM | `break_continue.rs:36-44`, `59-72` | `br` final non gardé après defer/cleanup pouvant terminer le bloc → double terminateur | `branch_if_live(target.*_block)` au lieu du `build_unconditional_branch` |
| D1 | — | `break_continue.rs:32-44`/`59-72` | cleanup-chain dupliquée break/continue | helper partagé (corrige aussi F3) |
| F7 | LOW? | `match_expr.rs:267-283` | or-pattern + bindings : store inconditionnel des deux branches → mauvaise valeur liée | vérifier rejet sema ; sinon conditionner le bind |
| F4 | LOW | `match_expr.rs:115-119` | `next_bb` terminal scellé seulement si `emit_panic_msg` est `noreturn` | confirmer terminaison côté `call_builder` |
| F5 | LOW | `match_expr.rs:38-126` | `match {}` → load d'alloca non initialisée | garde `arms.is_empty()` (si non rejeté en sema) |
| F6 | LOW | `control.rs:38`,`123` | cond/`lhs` non re-testé pour terminaison avant branche | confirmer invariant sema ou re-garder |
| R1/R2 | — | `match_expr.rs`,`diamond.rs`,`control.rs` | coercion « avant merge » éclatée/réinventée 3× | centraliser la coercion de jointure (idéalement stampée sema, CONV-001) |
| D2 | — | `control.rs:61-107` | `null_coalesce` hand-roll le diamant au lieu de `diamond.rs` | factoriser la jointure phi mort/vivant |

**Ordre d'attaque conseillé** : F1+F2 ensemble (même site, même fix de coercion ;
ce sont les deux seuls candidats *miscompilation/IR malformé* du lot) → F3+D1
ensemble (un helper qui ferme la fenêtre de double-terminaison) → confirmer
F4/F5/F6/F7 par samples avant d'écrire le moindre code. R1/R2/D2 sont des
consolidations à planifier une fois F1/F2 corrigés, pour empêcher la récidive.
