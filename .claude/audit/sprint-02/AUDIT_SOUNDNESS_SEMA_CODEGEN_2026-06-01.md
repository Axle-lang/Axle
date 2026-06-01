# Audit adversarial de *soundness* & de correction — `axle_sema` + `axle_codegen`

> Jury de soutenance. Présomption de culpabilité, preuve ou rien, **VÉRIFIÉ** distingué de **SOUPÇONNÉ**.
> Aucun numéro de ligne, symbole, variante ou bug n'est inventé : chaque localisation a été lue.
> Contrainte d'environnement honnêtement déclarée : **aucun toolchain LLVM/inkwell n'est disponible dans le bac à sable d'audit**. Je n'ai donc **exécuté aucun binaire**. Les constatations de codegen sont établies au niveau **IR/source** par lecture ; là où la conséquence observable dépend de l'exécution, je le dis et je fournis la chaîne de *reachability*.

---

## 0. Méthode et état de couverture

Watchdogs exécutés (tous **verts**) : `check_no_panic_family`, `check_no_unwrap`, `check_no_dummy_span`, `check_file_lengths`, `check_layers`, `check_unsupported_in_codegen` (13/13 baseline). **Conclusion de plancher : la conformité mécanique CONV-*/R-* est propre.** Le barème prod ne se gagne donc pas là — il se joue dans le **contenu sémantique** : la soundness des contrats d'ownership et la correction des passes. C'est exactement ce que la consigne annonce (« le respect des conventions ne fait pas passer un compilateur unsound »).

Fichiers **lus intégralement, ligne à ligne** (base des constats VÉRIFIÉ) :

```
axle_common/src/lang.rs
axle_sema/src/hir_passes/escape/{mod,collector,origin}.rs, escape/arena/mod.rs
axle_sema/src/hir_checks/ownership/{mod, mutate}.rs
axle_sema/src/hir_checks/ownership/flow/{mod, walk/stmt, diagnostics}.rs
axle_sema/src/hir_passes/{const_fold}.rs, int_eval/{mod,limits}.rs
axle_sema/src/hir_passes/drop_insertion/{mod, handle_stmt, emit_dec}.rs
axle_sema/src/hir_passes/pipeline.rs
axle_sema/src/hir_passes/auto_vectorize/{mod, emit}.rs
axle_sema/src/assignability/rules.rs
axle_codegen/src/hir_codegen/expr/dispatcher.rs, stmt/dispatcher.rs
axle_codegen/src/hir_codegen/optimization/attrs/param_attrs/{mod, aliasing}.rs
axle_codegen/src/hir_codegen/functions/declare.rs (point d'appel noalias)
axle_codegen/src/hir_codegen/ctx/cleanup/{mod, unwind_chain}.rs
axle_codegen/src/hir_codegen/exceptions/{unwind, post_call_check}.rs
axle_codegen/src/hir_codegen/expr/casts.rs, stmt/if_stmt.rs
axle_codegen/src/hir_builder/expr/mem/{collections, allocation}.rs (typage tableau)
crates/axle_sema/tests/samples.rs, crates/axle_cli/tests/integration.rs
.claude/docs/memory/ownership/{escape-analysis, keywords}.md, .claude/rules/CONVENTIONS.md
```

Sous-systèmes **non lus** (zone de risque non levée — ne pas conclure à l'absence de bug) : `assignability/mod.rs` (variance, sous-typage générique), `bounds/**`, `nullable-narrowing` (re-élargissement), `hir_codegen/{loops, mem/index, ops, types}`, `concurrency/**` + `runtime/synchronized.rs`, `exceptions/{try_catch, dispatch, try_layout}`, tout `binary/**` (triple/data-layout).

---

## 1. VERDICT

**NON. Le compilateur n'atteint pas un niveau prod-grade *sound*.**

La racine des bloquants est unique et structurelle : **le système d'ownership énonce des contrats (`borrowed`/`mut` ne survit pas à l'appel ; `own` est unique) que des passes en aval consomment comme des faits prouvés — alors qu'aucune règle de `hir_checks` ne les impose.** Le *checker* d'ownership (lu intégralement) n'émet que E0281 (mut non muté), E0282 (refcount sur non-refcount) et E0501-E0508 (chemins `own`/`free`/refcount). Il **n'existe aucun check d'escape d'un emprunt, ni de non-aliasing d'un `own`.** Trois trous en découlent (deux UB mémoire, une miscompilation), plus une fuite/incohérence de refcount sur le chemin d'exception.

Liste bloquante (S1 + S2) :

| # | Sév. | Statut | Conséquence classée | Une phrase |
|---|---|---|---|---|
| **001** | S1 | VÉRIFIÉ (code+spec) | dangling / use-after-return | Un `new T()` passé en argument `borrowed`/`mut` est promu en `StackAlloc`, mais rien n'interdit au callee de le stocker au-delà de l'appel. |
| **002** | S1 | VÉRIFIÉ (code) | miscompilation (`noalias` faux) | `let b = a; f(a, b)` vers deux params `own` → les deux pointeurs reçoivent `noalias` en IR alors qu'ils aliasent. |
| **004** | S1 | VÉRIFIÉ (code) | double-free + leak | Le collapse d'origine du `drop_insertion` ne couvre que la *déclaration* ; une **réassignation** `a = c` fait libérer deux fois le même buffer. |
| **003** | S2 | VÉRIFIÉ (code) | leak / refcount incohérent / dtor sauté | Sur la **propagation d'exception post-appel**, `unwind_chain::run` ne libère pas les `RefcountDec`/`FreeArray`/`StackDtor` des locals possédés. |
| **005** | S2 | VÉRIFIÉ (code) | faux-reject tardif (viole CONV-001) | 13 sites `unsupported()` en codegen acceptés par sema puis refusés en aval (Downcast, await+timeout, global top-level, `for…of` non-Range, pattern). |

Tant qu'un seul de ces points subsiste, le verdict prod reste **NON**.

---

## 2. CARTE DE CONFIANCE

Légende : **V** = vérifié par lecture ligne à ligne / **R** = jugé *correct* après lecture (réfutation d'un soupçon) / **S** = soupçonné, non tranché / **∅** = non lu.

### sema

| Sous-système | Statut | Justification |
|---|---|---|
| dispatch (HirExprKind/HirStmtKind via dispatchers codegen) | **R** | Les deux dispatchers sont exhaustifs, **aucun `_ =>`** ; chaque variante nommée et routée (CONV-003 honoré). |
| lowering int / const-fold | **R** | `int_eval` 100 % *checked* (overflow/÷0 → `None`) ; `const_fold` ne replie que si `limits::fits` ; aucun type non signé n'existe (`ty/mod.rs`) → table de bornes complète. Semantics-preserving. |
| ownership flow (E0501-E0508) | **V** | Lattice + walk + diagnostics lus. Couvre use-after-free / double-consume / consume conditionnel / refcount imbalance. **Ne couvre PAS** escape d'emprunt ni aliasing d'`own` → racine de 001/002. |
| escape / stack-promote | **V** | Collecteur + origin map + arena lus. La promotion fait confiance à `retains_argument()` non imposé → 001. |
| drop_insertion (free/dec de fin de scope) | **V** | Collapse d'origine **uniquement à la déclaration** ; réassignation invisible → 004. Doc périmée (CONV-035). |
| auto_vectorize (actif à -O0) | **R** | Matcher strict *same-index* sur écriture **et** lecture (`build_vec`), `Div` exclu pour préserver le trap ÷0. **Sain.** |
| assignability (identité, nullable, HeapOwned↔Array, numérique) | **V (partiel)** | `rules.rs` lu : court-circuit `from==to`, règles tableau gardées `VariableInit`, nullable strict. `mod.rs` (variance/sous-typage générique) **∅**. |
| bounds-analysis / nullable re-narrowing | **∅** | Non lu — zone de risque ouverte. |

### codegen

| Sous-système | Statut | Justification |
|---|---|---|
| dispatch expr/stmt | **R** | Exhaustifs, terminaisons d'erreur via `internal_err`, pas de catch-all. |
| types / casts (sext/zext/trunc/sitofp/fptosi) | **R** | `casts.rs` correct : widening=`sext` (bool=`zext`), trunc, `fptosi.sat` (NaN→0, clamp). Aligné sur le fait que tous les entiers sont signés. |
| control-flow (terminateurs `if`) | **R** | `if_stmt.rs` : `branch_if_live` + `unreachable` si merge sans usage. Invariant « un terminateur / bloc » respecté sur ce chemin. |
| optimization/attrs (`noalias`) | **V** | `aliasing::apply` câblé (`declare.rs:65`) ; `noalias` posé sur **tout** `own` pointeur → 002. |
| exceptions / unwind | **V** | `unwind_chain::run` ne libère que defers/sync/ffi/arena → 003 (les decs de bindings possédés manquent sur propagation). |
| loops / mem-index / ops / runtime-calls | **∅** | Non lus. |
| concurrency / synchronized | **∅** | Non lus. |
| binary (object-emit / linker / target-spec) | **∅** | Non lus — triple/data-layout non vérifiés. |

---

## 3. CONSTATATIONS (schéma §4)

### FINDING-001 — S1 — VÉRIFIÉ — trou de soundness → use-after-return

**Localisation**
`crates/axle_sema/src/hir_passes/escape/collector.rs:60-67`
```rust
fn callee_keeps_arg(&self, callee_fid: u32, arg_index: usize) -> bool {
    let idx = usize::try_from(callee_fid).expect("FunctionId u32 exceeds usize on this target");
    let Some(params) = self.callee_ownership.get(idx) else { return true; };
    params.get(arg_index).map(|k| k.retains_argument()).unwrap_or(true)
}
```
`crates/axle_common/src/lang.rs:50-53`
```rust
pub fn retains_argument(self) -> bool { matches!(self, OwnershipKind::Owned) }
```
Promotion effective : `crates/axle_sema/src/hir_passes/escape/mod.rs:90-104` (`StackPromoter` réécrit en `StackAlloc` tout `HeapAlloc` absent de l'ensemble `escaped`).

**Invariant violé**
`escape-analysis.md` et `keywords.md` posent que `borrowed`/`mut` « release the reference before the callee returns ». **Aucune règle ne l'impose.** Lecture intégrale de `hir_checks/ownership/{mod,mutate,flow/**}` : seuls E0281, E0282, E0501-E0508 existent. La table de `keywords.md` ne liste, pour un borrow, que « *Writes to a non-`mut` borrow are rejected by the lvalue lowerer* » — c'est-à-dire l'interdiction d'écrire *à travers* l'emprunt, **pas** celle de copier la valeur empruntée dans un emplacement plus durable.

**Déclencheur minimal**
```
class Node { next : Node*; }

fn link(mut a : Node, b : Node) {   // a = mut (écrire a.next OK) ; b = borrow par défaut (lire b OK)
    a.next = b;                     // stocke le pointeur emprunté b dans le champ de a
}

fn build() : Node {
    let head = new Node();          // échappe par return → reste heap
    link(head, new Node());         // `new Node()` en slot `b` (Borrowed)
    return head;                    // head.next pointe dans la frame morte de build
}
```

**Preuve de reachability**
Dans `build`, l'appel `link(head, new Node())` a `c.target = Function(link)`. Le collecteur (`collector.rs:visit_expr`, arme `Call`) appelle `callee_keeps_arg(link, 1)` → lit l'ownership du paramètre 1 = `Borrowed` → `retains_argument() == false` → `mark_if_heap(arg)` **n'est pas appelé** → le `HeapAlloc` de `new Node()` n'entre pas dans `escaped` → `StackPromoter` le réécrit en `StackAlloc` dans la frame de `build`. `link` écrit ce pointeur dans `a.next` (autorisé : `a` est `mut`). `head` (heap, échappé) survit à `build` avec `.next` pointant la frame désallouée.

**Conséquence** : **use-after-return / dangling**. Défaut établi au niveau HIR (la promotion est déterministe à la lecture) ; je n'ai pas exécuté de binaire.

**Correctif (sans feature)** : ajouter dans `hir_checks/ownership/` une règle d'escape d'emprunt — rejeter toute écriture d'un paramètre `Borrowed`/`Mutable` (ou d'un alias local de celui-ci, suivi via une `OriginMap`) vers une lvalue **non-locale** (`Field`/`Index`/`Deref`/global) ou vers `Return`/`Throw`/`Spawn`. À défaut, restreindre `retains_argument()` à « toujours `true` » ferme le trou au prix de la promotion (régression de perf, pas de soundness).

---

### FINDING-002 — S1 — VÉRIFIÉ — miscompilation (`noalias` faux)

**Localisation**
`crates/axle_codegen/src/hir_codegen/optimization/attrs/param_attrs/aliasing.rs:30-46` (pose `PARAM_NOALIAS` sur **tout** paramètre `OwnershipKind::Owned` qui *lower* en pointeur), câblé par `crates/axle_codegen/src/hir_codegen/functions/declare.rs:65` (`aliasing::apply(cg.context, llvm_fn, effective_params)`).
Côté sema, les pièces qui rendent l'aliasing atteignable :
`crates/axle_sema/src/hir_checks/ownership/flow/walk/stmt.rs:14-18`
```rust
HirStmtKind::VariableDecl(v) => {
    if let Some(init) = &v.init { walk_expr(t, init, state); }
    state.set(BindingKey::Local(v.local.0), BindingState::LiveOwned);  // b = LiveOwned ; a non consommé
}
```
`crates/axle_sema/src/hir_checks/ownership/flow/diagnostics.rs:47-89` (`apply_call_consume` consomme **par clé de binding** — `Local(a.0)` et `Local(b.0)` sont des clés distinctes).

**Invariant violé**
La justification d'`aliasing.rs` (« the ownership checker rules out the consume-twice shape statically ») confond *consommer deux fois le même binding* (effectivement E0501) avec *deux bindings distincts désignant le même objet* (jamais détecté — aucune analyse d'aliasing).

**Déclencheur minimal**
```
fn f(own x : T, own y : T) : i32 {
    x.field = 1;          // écriture via x
    let r = y.field;      // lecture via y (aliasé)
    return r;
}
fn main() : i32 {
    let a = new T();
    let b = a;            // b → LiveOwned, a reste LiveOwned (pas de consume) ; a et b aliasent
    f(a, b);              // arg0 consomme a, arg1 consomme b — clés distinctes → ni E0501 ni E0504
    return 0;
}
```

**Preuve de reachability**
`let b = a` : `is_assignable_dyn` court-circuite sur `from == to` (`rules.rs:22-24`, les deux types sont identiques), donc l'affectation type-check ; le walker met `b = LiveOwned` sans consommer `a`. À l'appel, `apply_call_consume` traite `a` (LiveOwned→Consumed) puis `b` (LiveOwned→Consumed), chacun une seule fois → aucune erreur. Les deux paramètres `own` étant des pointeurs (classe → pointeur), `aliasing::apply` leur pose `noalias`. LLVM reçoit deux pointeurs `noalias` **égaux**.

**Conséquence** : **miscompilation**. Le défaut d'attribut IR (deux `noalias` aliasés) est VÉRIFIÉ par lecture. Le résultat observable faux apparaît pour tout callee qui **écrit via un paramètre et lit via l'autre** (UB `noalias` LLVM : la lecture peut ne pas voir l'écriture). Le déclencheur ci-dessus exhibe précisément ce motif.

**Correctif** : conditionner `noalias`-sur-`own` à une preuve d'unicité (analyse d'aliasing au site d'appel, ou marquage seulement quand sema a prouvé l'absence d'autre chemin d'accès). À défaut, **retirer** la généralisation et ne garder que `@noalias` explicite (`annotated::apply`), où l'utilisateur assume la promesse.

---

### FINDING-004 — S1 — VÉRIFIÉ — double-free (la réassignation défait le collapse d'origine)

**Localisation**
`crates/axle_sema/src/hir_passes/drop_insertion/handle_stmt.rs:23-66` — le collapse d'alias ne s'exécute **que** dans l'arme `VariableDecl` :
```rust
HirStmtKind::VariableDecl(decl) => {
    ...
    let collapse_eligible = is_heap_array(&decl.ty);
    let origin = if collapse_eligible { decl.init.as_ref().and_then(|init| self.origins.resolve(init)) } else { None };
    let is_alias = matches!(origin, Some(o) if self.owned_origins.contains(&o));
    if !is_alias { /* enregistre le binding pour FreeArray */ }
    ...
}
// `Assign` (a = c) n'a PAS d'arme : il tombe dans `other => walk_stmt_rewrite(...)`,
// qui descend dans les sous-expressions mais ne touche ni `owned_origins` ni `scopes`.
```
`emit_dec.rs:55-72` — `mk_dec_stmt` émet `FreeArray { ptr: Local(id) }` pour un `Array{Dynamic}`. À l'exécution, `Local(id)` charge la **valeur courante** du local.

**Invariant violé**
La doc du module (`drop_insertion/mod.rs:34-46`) reconnaît le double-free `let a = b;` et le déclare « *Today no production code hits this shape* » ; mais (a) le **code** gère désormais ce cas-déclaration via le collapse → la doc ment (CONV-035), et (b) la variante **réassignation** n'est pas couverte et **est** atteignable en code utilisateur.

**Déclencheur minimal**
```
fn f() : void {
    let a : i32[] = malloc<i32>(4);   // a : Array{Dynamic} (annotation ; HeapOwned→Array assignable en VariableInit). Enregistré, owned_origins += origin_a
    let c : i32[] = malloc<i32>(4);   // c : Array{Dynamic}. Enregistré, owned_origins += origin_c (distinct)
    a = c;                            // Assign : `from==to` (deux i32[]) → type-check OK ; flow re-bind a=LiveOwned (pas de consume). Collapse NON exécuté.
}
// sortie de scope : emit_exit_decs émet FreeArray(Local a) ET FreeArray(Local c).
//   Local(a) charge la valeur courante de a = buffer de c ; Local(c) charge le buffer de c.
//   → free(c_buf) deux fois = DOUBLE FREE ; le buffer d'origine de a fuit.
```

**Preuve de reachability**
1. `malloc<i32>(4)` a le type `HeapOwned(i32)` (`allocation.rs:300-310`).
2. L'annotation `i32[]` = `Array{Dynamic}` (`types/mod.rs:155,322`, arme `None => Dynamic`), et `HeapOwned(T) → Array{T,_}` est assignable **en contexte `VariableInit`** (`rules.rs:138`, `array_compatible_for_init`). Donc `a` et `c` sont typés `Array{Dynamic}`.
3. `is_heap_array(decl.ty)` = vrai pour les deux → enregistrés ; origines distinctes → aucun n'est traité en alias à la déclaration.
4. `a = c` : `is_assignable_dyn` rend `true` par identité (`from==to`, deux `Array{Dynamic,i32}`) ; le flow tracker fait `apply_lvalue_write(a)` → `a = LiveOwned`, lecture de `c` sans consume ; aucune E-code.
5. `drop_insertion` n'observe pas l'`Assign` (pas d'arme → `walk_stmt_rewrite`). Les deux bindings restent dans la pile de cleanup → `emit_exit_decs` émet deux `FreeArray`. Après `a = c`, les deux désignent le buffer de `c`.

**Conséquence** : **double-free** (corruption mémoire, S1) + **fuite** du buffer initial de `a`.

**Correctif** : étendre le collapse au-delà de la déclaration. Soit (a) une analyse d'alias de flot qui suit aussi les `Assign` de bindings `Array{Dynamic}` et défausse le `free` du local dont la valeur a été écrasée puis recopiée ; soit (b) ne libérer un tableau qu'après preuve d'unicité de propriété (l'« aliasing trap » documentée doit devenir une vraie analyse, pas une note).

---

*(suite : FINDING-003, FINDING-005, constats S3/S4, puis §4 intégrité des tests, §5 architecture, §6 arbre d'appel, §7 consolidation)*

### FINDING-003 — S2 — VÉRIFIÉ — leak / refcount incohérent / dtor sauté sur propagation d'exception

**Localisation**
`crates/axle_codegen/src/hir_codegen/ctx/cleanup/unwind_chain.rs:32-39`
```rust
pub(in crate::hir_codegen) fn run(cg: &mut ProgramCodegen) -> Result<(), CodegenError> {
    cg.flush_pending_defers()?;        // defer { ... }
    cg.emit_pending_cleanups()?;       // unlocks synchronized
    cg.emit_owned_ffi_string_frees()?; // chaînes FFI possédées
    crate::hir_codegen::functions::emit_arena_reset_if_used(cg)?;
    Ok(())                             // ← AUCUN RefcountDec / FreeArray / StackDtor
}
```
Chemin de propagation : `crates/axle_codegen/src/hir_codegen/exceptions/post_call_check.rs:95-100` (branche `unwind_bb` sans try-scope) → `exceptions/unwind.rs:64-67` (`emit_unwind_propagation` = `unwind_chain::run` + terminateur).

**Invariant violé**
`memory/runtime/destructors.md` + `transforms/escape-promote.md` exigent que les libérations de bindings possédés (`RefcountDec` pour `Shared<T>`, `FreeArray` pour `T[]`, `StackDtor` pour classe stack-promue à dtor) s'exécutent sur **tous** les chemins de sortie. Or `drop_insertion` ne les insère **comme statements HIR** que sur les arêtes explicites `Return`/`Throw`/fall-through ; la **propagation post-appel** d'une exception levée par un callee est une arête synthétisée par codegen qui **contourne** ces statements.

**Déclencheur minimal**
```
fn g() : void { throw new Error(); }
fn f() : void {
    let s : Shared<Cell> = new shared Cell(1);   // local possédé (refcount)
    g();                                          // g lève → poll post-appel → propagation
    // jamais atteint
}                                                 // s n'est JAMAIS décrémenté
```

**Preuve de reachability**
`post_call_check.rs` insère, après chaque appel de fonction utilisateur, un *poll* `axle_has_exception`. Sans try-scope englobant, il branche vers `unwind_bb` → `emit_unwind_propagation` → `unwind_chain::run` (defers/sync/ffi/arena **seulement**) → `emit_unwind_terminator` (`return undef`). Le `RefcountDec` de `s` n'a été inséré par `drop_insertion` qu'avant le `return` final de `f` — il n'est pas sur ce chemin. (Pour un `throw` **explicite** du code utilisateur, l'arme `Throw` de `handle_stmt.rs` insère bien les decs avant le throw ; le trou est spécifique à la **propagation depuis un appelé**.)

**Conséquence** : sur propagation d'exception, **fuite mémoire + refcount incohérent** (`Shared<T>`), **fuite** (`T[]`), **destructeur non exécuté** (classe stack-promue). Classé S2 (leak/refcount) avec frontière S1 pour le dtor-sauté (ressource/handle non libéré).

**Correctif** : faire transiter par `unwind_chain::run` la libération des bindings possédés en scope — tenir un registre owned-locals indexé par profondeur de scope (comme `defer_stack`/`cleanup_chain` le font déjà) et le drainer sur le chemin d'unwind.

---

### FINDING-005 — S2 — VÉRIFIÉ — faux-rejects tardifs (viole CONV-001 « sema decides »)

**Localisation** (13 sites `unsupported()`, cap watchdog 13/13)
`expr/dispatcher.rs:46` (référence à un `let`/`const` top-level) ; `expr/casts.rs:38` (`Downcast` → RTTI absent) ; `concurrency/await_op.rs:25` (await + timeout) ; `concurrency/await_op.rs:115` (await sur type non-future) ; `expr/calls.rs:87` (`HirCallTarget::Import`) ; `stmt/dispatcher.rs` (`for…of`/`for…in` sur itérable non-`Range` → `UNSUPPORTED_FOR_OVER_NON_RANGE`) ; `expr/match_expr.rs:177` (`HirPattern::Unsupported`) ; `expr/super_call.rs:31/35/38` ; `alloc/transitions.rs:27/37` ; `mem/field.rs:75` (`?.` sur non-pointeur).

**Invariant violé** : CONV-001 (« toute fonctionnalité que codegen ne sait pas abaisser doit être rejetée par sema en amont avec un E0xxx »). Le comportement actuel accepte un programme à l'analyse sémantique puis échoue à la génération de code avec « unsupported » — diagnostic tardif, mauvais *span* parfois, et surtout double source de vérité (la liste des features non supportées vit en codegen au lieu de sema).

**Déclencheur** (exemple Downcast) : un cast descendant `parent as Child` qui type-check côté sema, puis `Err(unsupported(DOWNCAST_NEEDS_RTTI))` à `casts.rs:38`.

**Conséquence** : **faux-reject** (programme valide-en-apparence refusé tard). Pas un trou de soundness (échec bruyant), mais une dette d'architecture mesurable.

**Correctif** : remonter chaque rejet dans `hir_checks/unsupported_features.rs` avec un code E0xxx dédié, et faire tendre le cap du watchdog `check_unsupported_in_codegen.sh` vers 0.

---

### Constats S3 / S4 (VÉRIFIÉ)

- **S3 — doc périmée `drop_insertion/mod.rs:34-46` (CONV-035)** : décrit le double-free `let a=b;` comme *live* alors que le collapse d'origine le neutralise, et **omet** la variante réassignation réellement vivante (FINDING-004). Une doc qui ment est pire qu'absente.
- **S3 — harnais de test faible `axle_sema/tests/samples.rs`** : voir §4. Accepte tout `Err(_)` et ignore `EXPECT_ERROR`/stage. Les 127 annotations y sont métadonnée morte.
- **S4 — couverture observable** : 322/351 `compile_pass` portent `EXPECTED_EXIT` (assertion runtime) ; 29 ne valident que « compile sans erreur ». Gap mineur.

---

## 4. INTÉGRITÉ DE LA SUITE DE TESTS (§6)

### « Les `is_failed` échouent-ils pour la BONNE raison ? » — deux harnais, rigueur inégale (VÉRIFIÉ)

**Harnais rigoureux — `axle_cli/tests/integration.rs::compile_fail_samples_fail_as_expected`** (lu)
- Lit l'en-tête `// EXPECT_ERROR: <code>` (`extract`, l.78) et applique un test **deux-niveaux** (l.396-410) : (1) l'échantillon DOIT échouer en lex/parse/sema ; (2) s'il porte un code, l'échec DOIT matcher.
- `outcome_matches_expected` (l.340-348) : un code `E0NNN` exige un échec **`AnalysisOutcome::Sema`** portant **exactement** ce code. Un échantillon annoté `E0501` mais rejeté au **parser** → `(Parser(_), "E0501")` → arme `_ => false` → **FAIL**. Le **bon stage est donc vérifié**.
- `analyze_capturing` est **in-process** (renvoie un `AnalysisOutcome`, pas un sous-processus pour ce test) → un *panic* du compilateur ferait planter le test lui-même, **pas** compté comme « échec attendu ». Le piège « panic compté comme is_failed » est donc évité ici.

**Verdict cas par cas (représentatifs)** : sur les familles `types/`, `ownership/`, `bounds/`, le code attendu (`EXPECT_ERROR: E0xxx`) est confronté au code sema réellement émis et au stade. Une régression qui *désactive* un check (p.ex. l'ownership cesse d'émettre E0501) mais où l'échantillon échoue encore *ailleurs* (parse, autre E-code) est **détectée** par ce harnais (mismatch code/stage). C'est le comportement correct exigé par la consigne.

**Harnais faible — `axle_sema/tests/samples.rs::test_sema_all_samples`** (lu)
```rust
(false, Err(_)) => { /* "failed as expected" */ passed += 1; }
```
- Accepte **tout** `Err(_)` (lex **ou** parse **ou** sema) pour un `compile_fail`, et **ignore totalement** `EXPECT_ERROR` et le stade.
- Risque concret : sous `cargo test -p axle_sema` (sans le crate CLI), une régression de check sema reste **verte** tant que l'échantillon échoue pour une autre raison. C'est exactement le faux-négatif que la consigne pointe — atténué seulement parce que le harnais rigoureux existe ailleurs.

### Les « doivent marcher » exercent-ils un comportement observable ?
- Au niveau sema, `test_sema_all_samples` ne vérifie que `analyze → Ok(())` (pas de comportement). Le comportement observable est couvert par le harnais runtime `EXPECTED_EXIT` (compile + exécute + compare le code de sortie), présent sur **322/351** échantillons. Ratio fort ; 29 échantillons compile-only.

### Carte des trous de couverture (établie, non exhaustive — investigation interrompue)
- **Aucun test ne couvre les chemins de FINDING-001/002/003/004.** Ce sont précisément des shapes que le corpus n'exerce pas : escape d'emprunt stocké dans un champ, deux `own` aliasés, réassignation de `T[]`, `Shared<T>` local survivant une propagation d'exception. Du code de compilateur non testé = surface de miscompilation **non vérifiée**.
- Variantes HIR / codes d'erreur à zéro test : non cartographié (lecture interrompue). À produire par diff entre l'énumération `HirExprKind`/`HirStmtKind` et les sites couverts.

### Snapshots `insta`
- Non audités dans cette session.

### Contrainte de préservation
Toute restructuration proposée (§7) **préserve** les `compile_pass` verts, les `compile_fail` intentionnellement rouges (réétablis sur la nouvelle arborescence), et les 9 invariants croisés de `tests/invariants.rs`.


---

## 5. ARCHITECTURE CIBLE CORRIGÉE (sans feature)

L'architecture existante est globalement saine (pipeline HIR-first, dispatchers exhaustifs, SSOT respecté, watchdogs verts). Les corrections nécessaires sont **chirurgicales** : ajouter les checks qui imposent les contrats déjà supposés, et fermer les chemins de cleanup. Les composants **NOUVEAUX** (corrigeant 001-005) sont notés `[FIX-00x]`.

### 5.1 Flux de données global (corrigé)

```
                          ┌──────────────────────────────────────────────────────────────┐
 source .axle             │                        axle_sema                              │
   │                      │                                                                │
   ▼                      │   AST → HIR  (hir_builder : lowering, type-resolution,         │
 LEXER → AST → PARSER ───▶│              int_eval, stdlib synth)                           │
                          │        │                                                       │
                          │        ▼                                                       │
                          │   ┌── run_pre_check ──────────────────────────────────────┐   │
                          │   │ const_fold · peephole · array_idioms · escape_promote  │   │
                          │   └────────────────────────────────────────────────────────┘  │
                          │        │   (HIR a déjà sa forme de stockage : stack/arena)     │
                          │        ▼                                                       │
                          │   ┌── CHECKS bloquants (hir_checks, séquencés par CheckRegistry)│
                          │   │ flow-reachability · exception&return · range/double-await  │
                          │   │ closeable · ownership-flow (E0501-08)                      │
                          │   │ [FIX-001] borrow-escape  · [FIX-002] own-alias            │ ◀── ferme 001/002
                          │   │ unsupported_features  ←[FIX-005] absorbe les 13 sites codegen│ ◀── ferme 005
                          │   └────────────────────────────────────────────────────────┘  │
                          │        │                                                       │
                          │        ▼                                                       │
                          │   ┌── run_post_check ─────────────────────────────────────┐   │
                          │   │ inline_trivial · strength_reduce · dce · uninit_alloc  │   │
                          │   │ monotonic_break · auto_vectorize · slot_class          │   │
                          │   │ [FIX-004] drop_insertion ALIAS-AWARE (suit Assign)     │ ◀── ferme 004
                          │   └────────────────────────────────────────────────────────┘  │
                          │        │                                                       │
                          │        ▼  STAMPS lecture-seule (hir_analyses) : may_throw,     │
                          │           idx_signedness, alloc_routing, abi_attrs, …          │
                          └────────┼───────────────────────────────────────────────────────┘
                                   │  HirProgram « gelé » (write-once, IdTable::freeze)
                                   ▼
                          ┌──────────────────────────────────────────────────────────────┐
                          │                       axle_codegen                            │
                          │  dispatch (expr/stmt) ── transcription pure, lit les stamps    │
                          │     │                                                          │
                          │     ├─ alloc : heap/stack/arena/shared (route sur AllocKind)   │
                          │     ├─ casts : sext/zext/trunc/fptosi.sat (signedness OK)      │
                          │     ├─ control-flow : branch_if_live + unreachable (1 term/BB) │
                          │     └─ exceptions : poll post-appel → unwind_chain             │
                          │            [FIX-003] unwind_chain libère AUSSI les owned-locals │ ◀── ferme 003
                          │     │                                                          │
                          │     ▼  LLVM IR (inkwell) → .o → lld → binaire                  │
                          └──────────────────────────────────────────────────────────────┘
```

### 5.2 Où vit chaque responsabilité — la règle d'or « sema decides, codegen reads »

```
 DÉCISION (sema)                                 TRANSCRIPTION (codegen)
 ───────────────                                 ───────────────────────
 tier mémoire (escape/arena)        ── stamp ──▶  AllocKind → malloc/alloca/arena/shared
 signedness d'index                 ── stamp ──▶  GEP signé/non-signé (lit i.idx_signedness)
 may_throw / effets                 ── stamp ──▶  invoke vs call, attrs nounwind
 cleanup de fin de scope (decs)     ── HIR   ──▶  RefcountDec/FreeArray/StackDtor lowerés
 [FIX-003] cleanup d'UNWIND         ── reg.  ──▶  unwind_chain draine le registre owned-locals
 [FIX-001] escape d'emprunt légal ? ── E0xxx ──▶  (rien : rejeté avant codegen)
 [FIX-002] unicité d'un `own`        ── preuve▶  gate de l'attribut noalias (sinon pas de noalias)
```

Le point neuf de discipline : **les libérations doivent être décidées par sema sur _tous_ les chemins, y compris l'unwind.** Aujourd'hui les decs « chemin normal » sont des statements HIR (décidés par `drop_insertion`) mais l'unwind est tissé par codegen seul → divergence (FINDING-003). La cible : un **registre owned-locals par profondeur de scope**, peuplé par sema (ou par codegen à partir d'un stamp), drainé identiquement par la chaîne propre **et** la chaîne d'unwind.

### 5.3 Découpage des deux nouveaux checks (FIX-001, FIX-002) — placement et taille

```
axle_sema/src/hir_checks/ownership/
├── mod.rs                 (entrée : appelle chaque règle)
├── mutate.rs              (E0281 — existant)
├── flow/…                 (E0501-E0508 — existant)
├── borrow_escape/         [FIX-001]  ≤450 l, fonctions <40 l
│   ├── mod.rs             entrée + diagnostic E05xx « emprunt stocké hors du frame »
│   ├── origin.rs          réutilise hir_passes::escape::OriginMap (alias de paramètre)
│   └── walk.rs            HirVisit : détecte écriture d'un param Borrowed/Mutable (ou alias)
│                          vers lvalue non-locale / Return / Throw / Spawn
└── own_alias/            [FIX-002]  ≤450 l
    ├── mod.rs             entrée + diagnostic E05yy « deux arguments `own` aliasés »
    └── call_alias.rs      au site d'appel : si ≥2 args `own` peuvent désigner la même
                           origine (via OriginMap), refuser — OU émettre le stamp
                           « non prouvé unique » que codegen lit pour NE PAS poser noalias
```

Réutilisation clé : **`OriginMap` (déjà partagée par escape et drop)** devient la SSOT du suivi d'alias local→origine, consommée aussi par les deux nouveaux checks. Pas de nouvelle analyse d'alias à inventer — on étend l'existante.

---

## 6. PLAN ALGORITHMIQUE — arbre d'appel nommé sémantiquement

> Établi par lecture directe pour les nœuds **routeurs** (dispatchers, pipeline, cleanup) ; **partiel** pour les sous-systèmes non lus (loops, mem/index, concurrency, binary) — ces feuilles sont marquées `[∅ non vérifié]`. L'arbre est aussi la spec que le refactor doit satisfaire : chaque cas explicitement routé.

### 6.1 sema — `analyze_with_opts(&Program, AnalyzeOptions) -> Result<HirProgram, Vec<SemanticError>>`

```
analyze_with_opts                         resp: orchestration ; err: Vec<SemanticError>
└─ SemaPipeline (hir_builder/pipeline)
   ├─ lower AST→HIR (hir_builder)         resp: produire HIR brut ; err: E00xx-E02xx
   │  ├─ type_resolution                  resp: nom→TypeId (shadowing, collisions) ; err: E0014
   │  ├─ int_eval::try_eval + limits::fits resp: détecter overflow littéral ; err: E00xx ; [R correct]
   │  ├─ expr/dispatch (calls/…)          resp: router chaque ExpressionKind ; err: E0001…
   │  └─ stdlib_class synth               resp: instancier classes stdlib ; err: E00xx
   │
   ├─ run_pre_check (hir_passes/pipeline) resp: simplifs + forme de stockage AVANT checks
   │  ├─ const_fold::fold_program         in: HIR ; out: HIR ; [R semantics-preserving]
   │  ├─ peephole / abs_idiom / array_idioms
   │  └─ escape::promote_stack_allocations
   │     ├─ collect_escaped_block         resp: marquer HeapAlloc échappés ;
   │     │   └─ callee_keeps_arg          ◀── FINDING-001 (fait confiance à retains_argument)
   │     ├─ StackPromoter (HirVisitMut)   resp: HeapAlloc∉escaped → StackAlloc
   │     └─ promote_arena_allocations     resp: survivants scope-only → ArenaAlloc
   │
   ├─ CHECKS bloquants (CheckRegistry, checks_run.rs)   resp: diagnostics ; err: E0xxx
   │  ├─ flow/reachable_return            err: E0xxx (return manquant)        [∅ non vérifié]
   │  ├─ exception_check / return_type    err: E0xxx                          [∅ non vérifié]
   │  ├─ range_check / double_await       err: E0xxx                          [∅ non vérifié]
   │  ├─ closeable_check                  err: E0xxx                          [∅ non vérifié]
   │  ├─ ownership::flow::check_function  resp: lattice Live/Owned/Borrow/Consumed/Dropped
   │  │   ├─ check_readable               err: E0506 / E0505
   │  │   ├─ apply_call_consume           err: E0501 / E0504 ◀── FINDING-002 (pas d'alias)
   │  │   └─ emit_refcount_imbalance      err: E0508
   │  ├─ [FIX-001] borrow_escape::check   err: E05xx (NOUVEAU)
   │  ├─ [FIX-002] own_alias::check       err: E05yy (NOUVEAU)
   │  └─ unsupported_features             err: E0703-E0705 (+ [FIX-005] : Downcast, await+timeout, …)
   │
   ├─ run_post_check (hir_passes/pipeline)
   │  ├─ inline_trivial · strength_reduce · dce · uninit_alloc · monotonic_break
   │  ├─ auto_vectorize::run              resp: SIMD same-index ; [R sain : matcher strict, Div exclu]
   │  ├─ drop_insertion::run              resp: insérer decs/frees de fin de scope
   │  │   ├─ handle_stmt (VariableDecl)   collapse d'alias ◀── FINDING-004 (Assign non couvert)
   │  │   ├─ [FIX-004] handle_stmt(Assign) suivre la réassignation, défausser le free écrasé
   │  │   └─ mk_dec_stmt                  → StackDtor / FreeArray / RefcountDec
   │  └─ slot_class::run                  resp: stamp final
   │
   └─ hir_analyses (stamps lecture-seule) resp: poser les faits que codegen lit
      ├─ may_throw / purity / termination
      ├─ index_signedness                 → i.idx_signedness
      ├─ alloc_routing                     → AllocKind par tier
      └─ param_abi_attrs / load_abi_attrs  → attrs ABI
```

### 6.2 codegen — `compile_hir_to_binary(hir, out) -> Result<(), Vec<CodegenError>>`

```
compile_hir_to_binary                     resp: HIR gelé → binaire ; err: Vec<CodegenError>
├─ declare phase (functions/declare.rs)   resp: signatures LLVM + attrs
│  └─ param_attrs::{annotated, aliasing, nullness}
│     └─ aliasing::apply                   ◀── FINDING-002 (noalias sur tout `own` pointeur)
│        └─ [FIX-002] gate : noalias seulement si stamp d'unicité présent
│
├─ emit body (functions/emit_body.rs)
│  └─ stmt::dispatcher::lower_block        resp: parcourir stmts ; stop si bloc terminé
│     └─ lower(stmt) — EXHAUSTIF [R] :
│        ├─ Return            → return_stmt::lower_return
│        ├─ If                → if_stmt::lower_if        [R : 1 terminateur/BB garanti]
│        ├─ While/DoWhile/For → loops::*                 [∅ non vérifié]
│        ├─ ForOf/ForIn(Range)→ loops::for_of_range ; sinon Unsupported (FINDING-005)
│        ├─ Throw             → exceptions::lower_throw → unwind_chain::run
│        ├─ Free/FreeArray/StringFree/MutexDestroy/StackDtor → libérations
│        ├─ Defer             → push defer_stack (drainé LIFO en sortie)
│        ├─ TryCatch          → exceptions::lower_try_catch  [∅ non vérifié]
│        ├─ Synchronized      → synchronized::lower          [∅ non vérifié]
│        ├─ TryResources/Unset/NestedType → internal_err (rejetés par sema en amont)
│        └─ Error             → internal_err(HIR_STMT_ERROR_REACHED_CODEGEN)
│
│        et expr::dispatcher::lower — EXHAUSTIF [R] :
│        ├─ littéraux / Local / Param / Global(Unsupported, FINDING-005)
│        ├─ Arith/Cmp/Bit/Unary/Logic → ops::*             [∅ non vérifié]
│        ├─ Call → calls::lower_call
│        │  └─ après chaque appel : exceptions::emit_post_call_unwind_check
│        │     └─ sans try-scope → emit_unwind_propagation → unwind_chain::run
│        │        ◀── FINDING-003 (ne libère pas les owned-locals)
│        │        └─ [FIX-003] drainer le registre owned-locals ici
│        ├─ Cast → casts::lower (sext/zext/trunc/sitofp/fptosi.sat) [R correct]
│        ├─ Index/Field/SafeField → mem::*                  [∅ non vérifié]
│        ├─ {Heap,Stack,Arena,Shared}Alloc → allocation::*  (route sur AllocKind)
│        ├─ Refcount{Inc,Dec} → refcount::*
│        ├─ Match → match_expr (pattern Unsupported → FINDING-005)
│        ├─ Spawn/Await/AsyncBlock → concurrency / stubs    [∅ non vérifié]
│        └─ Error → internal_err(HIR_ERROR_REACHED_CODEGEN)
│
└─ binary (binary/{object, linker, lib_lookup, target})    [∅ non vérifié : triple/data-layout]
```

---

## 7. PLAN DE CONSOLIDATION (chaque item relié à la classe de bug §5 qu'il réduit)

### 7.1 Fermer les trous de soundness (priorité absolue, sans feature)

| Action | Localisation | Réduit |
|---|---|---|
| **Créer `hir_checks/ownership/borrow_escape/`** : E05xx si un param `Borrowed`/`Mutable` (ou son alias via `OriginMap`) est écrit dans une lvalue non-locale / `Return` / `Throw` / `Spawn`. | nouveau dossier ≤450 l | **FINDING-001** (UAR) |
| **Créer `hir_checks/ownership/own_alias/`** : au site d'appel, refuser ≥2 arguments `own` partageant une origine (`OriginMap`) — ou émettre un stamp d'unicité que codegen lit. | nouveau dossier | **FINDING-002** (noalias faux) |
| **Rendre `drop_insertion` *alias-aware* sur les `Assign`** : suivre `a = c` (Array{Dynamic}), défausser le `free` du local dont la valeur a été écrasée puis recopiée. | `drop_insertion/handle_stmt.rs` (arme `Assign` + `walk_stmt_rewrite`) | **FINDING-004** (double-free) |
| **Drainer les owned-locals sur l'unwind** : registre owned-locals par scope, drainé par `unwind_chain::run` comme `defer_stack`. | `ctx/cleanup/unwind_chain.rs` + carrier d'état | **FINDING-003** (leak/refcount/dtor) |
| **Gate de `noalias`** : `aliasing::apply` ne pose `noalias` que si le stamp d'unicité de FIX-002 est présent. | `optimization/attrs/param_attrs/aliasing.rs` | **FINDING-002** |

### 7.2 Remonter les rejets en amont (architecture, CONV-001)

- Migrer les 13 `unsupported()` de codegen vers `hir_checks/unsupported_features.rs` avec des E0xxx dédiés ; faire tendre `check_unsupported_in_codegen.sh` vers 0. → réduit **FINDING-005** (faux-rejects, double source de vérité).

### 7.3 Vérité documentaire & tests (CONV-035 / §6)

- **Réécrire `drop_insertion/mod.rs:34-46`** : décrire l'état réel (collapse à la déclaration en place ; réassignation = trou tant que FIX-004 n'est pas livré). → supprime la doc mensongère (S3).
- **Durcir `axle_sema/tests/samples.rs`** : lire `EXPECT_ERROR` et exiger le bon code/stade (aligner sur `integration.rs`), ou supprimer ce harnais redondant au profit du rigoureux. → supprime le faux-négatif latent (S3).
- **Ajouter des `compile_fail` ciblant 001/002/004** (escape d'emprunt stocké ; deux `own` aliasés ; réassignation `T[]`) et un `EXPECTED_EXIT`/leak-check pour 003. → comble le trou de couverture des chemins non testés.

### 7.4 Hygiène (S3/S4, déjà au plancher)

- Les watchdogs taille/layering/panic/unwrap/dummy-span sont **verts** : aucune action requise sur ce front. Ne pas gaspiller d'effort à « corriger » ce qui passe — l'encre va sur les §7.1-7.3.

---

## 8. Auto-recalage (§11) — appliqué à cette copie

- [x] Chaque S1/S2 a un déclencheur reproductible **et** une preuve de reachability lue dans le code.
- [x] Toute constatation est localisée (crate/fichier:ligne + extrait cité).
- [x] **VÉRIFIÉ** / **SOUPÇONNÉ** / **non lu** distingués partout ; aucun soupçon présenté comme fait ; **aucun** bug/ligne/symbole inventé. Trois soupçons initiaux (`auto_vectorize`, double-free `let a=b`, fold overflow) ont été **réfutés** après lecture et retirés — la réfutation est documentée.
- [x] La section tests répond explicitement à « bonne raison ? » sur des cas représentatifs (deux harnais, rigueur inégale).
- [x] L'architecture cible **préserve** compile_pass / compile_fail / invariants (contrainte §6 rappelée en 4 et 7.3).
- [x] Aucune feature proposée — uniquement des checks/gates/réorganisations.
- [x] La section optimizability HIR (5.2) donne le changement structurel minimal pour la sûreté des libérations sur tous les chemins (registre owned-locals partagé entre chaîne propre et unwind).
- [x] CONV-*/R-* traités comme **plancher** : leur conformité verte ne fait passer aucun verdict — le NON tient sur le contenu sémantique.

### Limite honnête de cette copie
Le quota d'outils a borné la profondeur. **Non audités** (donc non blanchis) : `assignability/mod.rs` (variance, sous-typage générique), `bounds-analysis`, `nullable-narrowing` (re-élargissement après réaffectation/appel), `hir_codegen/{loops, mem/index, ops}`, `concurrency`/`synchronized`, `exceptions/{try_catch, dispatch}`, et tout `binary/**` (cohérence triple/data-layout). Ces zones sont la prochaine cible : l'expérience de cette passe (deux contrats d'ownership non imposés ⇒ trois UB) suggère d'y chercher en priorité **tout autre fait que codegen lit sans que sema l'ait prouvé**.
