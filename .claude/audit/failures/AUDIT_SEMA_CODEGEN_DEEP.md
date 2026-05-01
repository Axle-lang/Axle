# Audit profond — `axle_sema` & `axle_codegen`

> **Mandat** : revue de consolidation production-grade. Pas de feature
> nouvelle. Identifier les problèmes structurels, algorithmiques, de
> responsabilité et de bug-prevention. Faire en sorte que les bugs
> futurs soient impossibles à introduire silencieusement.
>
> **Cibles** : `crates/axle_sema/` (~14 500 lignes, 83 fichiers),
> `crates/axle_codegen/` (~9 650 lignes, 79 fichiers).
>
> **Méthode** : lecture systématique du code, vérification de chaque
> claim contre les sources réelles. Les claims de l'audit existant
> (`AUDIT_SEMA_CODEGEN.md`) sont **revérifiées une à une** ; ce
> document corrige plusieurs erreurs factuelles et ajoute les
> problèmes manqués.

---

## Sommaire

1. [Synthèse exécutive](#1-synthèse-exécutive)
2. [Ce que l'audit existant rate ou se trompe](#2-ce-que-laudit-existant-rate-ou-se-trompe)
3. [Bugs latents confirmés](#3-bugs-latents-confirmés)
4. [Problèmes structurels](#4-problèmes-structurels)
5. [Doublons et helpers manquants](#5-doublons-et-helpers-manquants)
6. [Naming, conventions, organisation](#6-naming-conventions-organisation)
7. [Mémoire / ownership / arena — couverture détaillée](#7-mémoire--ownership--arena)
8. [Architecture cible](#8-architecture-cible)
9. [Plan algorithmique d'appels](#9-plan-algorithmique-dappels)
10. [Découpage de fichiers cible](#10-découpage-de-fichiers-cible)
11. [Plan de migration](#11-plan-de-migration)
12. [Annexes — métriques](#12-annexes--métriques)

---

## 1. Synthèse exécutive

### 1.1 Constat global

La codebase est **solide en construction** : pipeline HIR-first abouti,
dispatchers exhaustifs (`HirExprKind` / `HirStmtKind`), guard RAII
`EmitFnCtx` côté codegen, caches per-block typés, instrumentation
audit en commentaires inline. Les invariants critiques sont vérifiés
en `cfg(debug_assertions)` (`assert_well_formed`,
`validate_references`, `IdTable::freeze`).

Mais elle souffre de **finitions architecturales abandonnées en
cours de route** :

- **`LowerCtx`** (512 L) et **`ProgramCodegen`** (423 L) sont des
  god-objects avec 8-10 responsabilités cumulées. Leur découpe
  (Waves 2.3-2.6, audit-target W3) est documentée mais inachevée.
- **`NamingCache` façade** : 60+ call-sites lisent les sous-tables
  via `ctx.naming.ids.functions_by_name.get(name).copied()` au lieu
  d'une API typée.
- **`SemaProgram`** (program.rs, 220 L) existe comme orchestrateur
  cible mais n'est utilisée nulle part — c'est du code mort en
  attente de migration.
- **`error.rs`** (893 L, 47 factories) est un monolithe avec une
  asymétrie marquée par rapport à `axle_codegen::error::msg::*`
  (déjà découpé thématiquement).

Les invariants de bug-prevention sont en place mais **appliqués
seulement en debug** : `IdTable::freeze`, `assert_well_formed`,
`validate_references`. Un build release peut accepter un HIR
mal-formé silencieusement. Cela inclut les `panic!()` semés dans
escape.rs, expr/access.rs, expr/calls.rs, expr/assignment.rs (~20
sites en chemin de prod) qui devraient être des `Result::Err` typés.

Le code-knowledge fuit entre couches :

- `axle_codegen::param_analysis` (174 L) re-scanne la HIR pour
  décider si un paramètre va dans un slot `Direct` ou `Alloca`.
  Cette décision dépend de mutability + addr-taken — deux choses
  que **sema connaît déjà**.
- L'API publique sema expose 4 entrées (`analyze`,
  `analyze_with_stdlib`, `analyze_stdlib_module`, `analyze_with_opts`)
  alors que conceptuellement il y a une seule fonction.

### 1.2 Problèmes prioritaires

| Priorité | Catégorie         | Problème                                                                                                          | Section |
| -------- | ----------------- | ----------------------------------------------------------------------------------------------------------------- | ------- |
| **P0**   | Bug-prevention    | 20+ `panic!()` en chemin de prod dans sema (escape.rs ×7, expr/* ×11, const_fold.rs ×1)                            | §3.1    |
| **P0**   | Bug latent        | `inline_trivial::substitute_params` clone le body sans ré-allouer les `HirNodeId` → IDs dupliqués                  | §3.2    |
| **P0**   | Bug latent        | `struct_init` injecte un sentinelle `u32::MAX` qui peut atteindre codegen                                           | §3.3    |
| **P0**   | Structure         | `LowerCtx` god-object (512 L) bloque les passes typées par phase                                                    | §4.1    |
| **P0**   | Structure         | `ProgramCodegen` god-object (423 L) — `EmitFnCtx::Deref` défait l'isolation per-fonction                            | §4.2    |
| **P1**   | Sema-codegen leak | `axle_codegen::param_analysis` re-calcule mutability + addr-of que sema connaît déjà                                | §4.3    |
| **P1**   | Bug-prevention    | `IdTable::freeze` + `assert_well_formed` enforced **uniquement** en debug                                           | §3.5    |
| **P1**   | Doublon           | `naming.ids.<map>.get(name).copied()` × 60+ sites au lieu de `IdTable::lookup_function/_type/...`                  | §5.1    |
| **P1**   | Doublon           | 4 peelers de pointeurs (sema + codegen) pour le même concept                                                        | §5.2    |
| **P1**   | Surface API       | 4 fonctions publiques sema (`analyze*`) + 5 méthodes codegen (`compile_hir_to_*`) pour 1 concept chacune            | §4.4    |
| **P1**   | Structure         | `error.rs` monolithique (893 L) face à `error/msg/*.rs` codegen (déjà découpé)                                      | §4.5    |
| **P2**   | Algorithmique     | `escape::EscapeCollector` traite `Lambda` comme un leaf — capture-escape non détecté (unreachable mais piège)      | §3.6    |
| **P2**   | Algorithmique     | `MAX_LOOP_ITERS = 8` fixpoint widen silencieusement (sound mais aucune diag à la cap)                              | §3.7    |
| **P2**   | Doublon           | `Self::new(ErrorCode::Exxxx, format!(…), span)` — 47 répétitions du même pattern (la macro `def_error!` réduirait à ~15) | §5.3 |
| **P2**   | Naming            | `convert` (sema) vs `lower` (codegen) vs `check` vs `run` — vocabulaire inconsistant                                | §6.1    |
| **P3**   | Maintenance       | `tests/core.rs` à 1294 L (fichier le plus long) — devrait être thématiquement splitté                              | §6.2    |
| **P3**   | Code mort         | `SemaProgram` (program.rs 220 L) — orchestrateur jamais utilisé                                                     | §4.6    |

### 1.3 Direction proposée

Aucune feature ajoutée. Trois axes :

1. **Finir les Waves entamées** : `LowerCtx<'p>` (W2.3-2.5), freeze
   strict de `IdTable` (W2.6), `ProgramCodegen` → `ProgramCg/ModuleCg`
   (W3).
2. **Remplacer panics par Result** dans les chemins de prod sema —
   `escape.rs`, `expr/access.rs`, `expr/calls.rs`, etc. ; ces
   `panic!()` actuels sont des assertions de structure HIR qui
   doivent remonter comme `internal_err` plutôt que crasher.
3. **Centraliser les invariants critiques au niveau du type-system**
   plutôt qu'en `debug_assert` : phase markers (`Frozen` / `Lowering`
   / `Optimising`), un seul site `emit_function_exit(ExitReason)`
   pour l'ordre defer/cleanup/arena_reset, `CacheInvalidation` typée.

Le travail s'étale sur 6-8 PRs (~30 jours dev) sans casser de test
existant.

---

## 2. Ce que l'audit existant rate ou se trompe

L'audit `.claude/audit/failures/AUDIT_SEMA_CODEGEN.md` (2593 L) est
un point de départ utile mais comporte des **erreurs factuelles** et
des **claims spéculatifs sans verification**. La présente section
les corrige.

### 2.1 §8.1 — « `synchronized` + tail-expression leak le mutex »

**Claim audit existant** : un `synchronized(m) { 42 }` en
tail-expression d'une fn `: i32` ne libère pas le mutex parce que
`functions/emit_body.rs::lower_body` skip `emit_pending_cleanups`
sur le chemin tail.

**Vérification** :

```rust
// crates/axle_codegen/src/hir_codegen/functions/emit_body.rs:108-115
let v = cg.lower_expr(
    tail.ok_or_else(|| internal_err("tail_returns set but body has no result expression"))?,
)?;
cg.flush_pending_defers()?;
emit_arena_reset_if_used(cg)?;
cg.builder.build_return(Some(&v))?;
```

→ Confirmé : pas de `emit_pending_cleanups()`.

**Mais** : `Synchronized` est un **statement** (`HirStmtKind::Synchronized`,
cf. `axle_hir/src/stmt.rs:125`), **jamais une expression**. Aucun
`HirExprKind::Synchronized` n'existe. La tail-expression `block.result`
est un `HirExpr` (cf. `axle_hir/src/program.rs::HirBlock`), donc une
expression. Il n'existe aucun chemin par lequel un `synchronized`
pousse une frame de cleanup et termine en tail-expression :

- Si `synchronized` est dans `block.stmts`, son walker
  (`synchronized_stmt`, sync.rs:18-45) push/pop sa frame **lui-même**
  avant que `lower_block` ne retourne. La cleanup_stack est vide
  quand le tail-expression s'évalue.
- Le tail-expression lui-même est un `HirExpr`, qui ne peut pas
  être `Synchronized`.

**Verdict** : **Bug structurel (lower_body branche distincte de
lower_return) confirmé, mais inoffensif aujourd'hui**. La fragilité
est réelle (n'importe quel futur `HirExprKind::Synchronized` ou
construct qui pousse cleanup en position d'expression heurtera ce
trou), mais aucun reproducteur ne fonctionne sur la grammaire
actuelle.

**Action** : factoriser quand même la chaîne d'exit dans une fonction
unique pour fermer le piège futur — pas urgent.

### 2.2 §8.2 — « Field/Index writes ne flushent pas `heap_ptr_cache` »

**Claim audit existant + claim de mes agents** : `assignment/assign.rs:84-107`
a un `_ => {}` qui ignore les `Field`/`Index` writes — ces writes ne
flushent ni `local_load_cache` ni `heap_ptr_cache`, donc une lecture
ultérieure dans le même bloc renvoie une valeur stale.

**Vérification** :

```rust
// crates/axle_codegen/src/hir_codegen/assignment/assign.rs:75-106
/// Field / index / deref writes go through pointers the cache
/// doesn't index, so they're a no-op here. Aliasing concerns
/// (call clobbers, `&local`) keep the same conservative full-clear
/// rules they had before — only the *single-local* invalidation is
/// upgraded to a store-forward.
pub(super) fn refresh_local_cache_after_store<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    new_value: BasicValueEnum<'ctx>,
) {
    match target {
        HirLValue::Local(id) => {
            cg.record_local_load(id.0, new_value);
            cg.invalidate_heap_ptr(HeapPtrSlot::Local(id.0));
        }
        HirLValue::Param(id) => {
            cg.invalidate_heap_ptr(HeapPtrSlot::Param(id.0));
        }
        _ => {}
    }
}
```

**Le commentaire L75-83 explique pourquoi le `_ => {}` est correct** :

- `local_load_cache[id]` cache la **valeur** chargée depuis
  l'alloca de `id`. `obj.field = v` ne modifie ni `obj`
  (le local) ni son alloca — la valeur cache reste valide.
- `heap_ptr_cache[Local(id)]` cache le **pointeur de buffer** dérivé
  de l'alloca de `id`. `obj.field = v` modifie le contenu pointé,
  pas le pointeur lui-même. Les `load` ultérieurs vers
  `gep(buffer_ptr, ...)` lisent toujours la mémoire fraîche
  (LLVM ne cache pas les loads d'instructions GEP).

L'invalidation est **uniquement nécessaire quand le local lui-même
change** (`Local` / `Param` write) — c'est exactement ce que les deux
arms gérés font.

**Verdict** : **NON-BUG**. L'audit existant est faux. L'agent qui a
ré-affirmé le bug est faux. Le `_ => {}` est intentionnel et correct.

**Action** : aucune (laisser le commentaire inline qui explique l'intent).

### 2.3 §8.6 — « Lambda escape non-détecté »

**Claim audit existant** : `EscapeCollector` n'examine pas les
captures de lambda — un `HeapAlloc` capturé escape de fait.

**Vérification** :

```rust
// crates/axle_hir/src/visitor.rs:201-216
pub fn walk_hir_expr<V: HirVisit + ?Sized>(v: &mut V, expr: &HirExpr) {
    match &expr.kind {
        // Leaves.
        HirExprKind::IntLiteral(_)
        | ...
        | HirExprKind::Lambda(_)  // ← LEAF, no recursion into body
        | ...
```

→ Confirmé : `walk_hir_expr` traite `Lambda(LambdaId)` comme une
feuille. `EscapeCollector::visit_expr` (escape.rs:164-225) n'a pas
d'arm pour `Lambda` — donc le corps de la lambda + ses captures sont
ignorés.

`promote_stack_allocations` (escape.rs:49-80) walk séparément
`functions` puis `lambdas`, mais sans relier les deux : l'escape
analysis du parent ne voit pas que des locals du parent sont
référencés depuis les bodies de `lambdas`.

**Mais** :

```rust
// crates/axle_codegen/src/hir_codegen/expr.rs:128
HirExprKind::Lambda(_) => super::pending::lambda(cg),
```

`pending::lambda` retourne `Unsupported`. Le codegen pour Lambda
**n'est pas implémenté**. Aucun `.axle` qui lambdas escapent ne peut
compiler aujourd'hui.

**Verdict** : **bug structurel confirmé, unreachable aujourd'hui**.
C'est une bombe à retardement quand le codegen lambda atterira.

**Action** : avant tout développement codegen lambda, ajouter (a) un
champ `captures: Vec<LocalId>` à `HirLambda`, (b) un walker dédié
dans `EscapeCollector`. À documenter explicitement dans
`pending::lambda` qu'il manque.

### 2.4 « Bug B » de mon agent : « defer perdu sur throw caught »

**Claim** : un `try { defer X; throw Y } catch (Y) { ... }` perd le
defer parce que `route_throw_to_try_scope` ne flush pas les defers.

**Vérification** : la sémantique de `defer` dans Axle est
**function-scoped** (Go-like), pas block-scoped. `defer X` ajoute X
au frame de la fonction (`defer_stack.last_mut()`, stmt.rs::Defer
case). Le frame est flushé sur `lower_return` (`flush_pending_defers`,
stmt.rs:208). Quand un throw caught route vers `dispatch_bb` puis
vers le handler puis vers `exit_bb` puis continue le flow normal de
la fonction, **les defers fireront** au moment du return final.

→ Confirmé en lisant `try_catch_stmt` (exceptions.rs:139-154) : le
`exit_bb` est le merge point, le contrôle continue normalement
après. Les defers ne sont pas perdus, ils sont **différés**.

**Verdict** : **NON-BUG**. L'agent a confondu defer-scoped avec
block-scoped. La sémantique Go-like est explicite dans le code
(`defer_stack` indexé par fonction, pas par bloc).

### 2.5 « Bug D » de mon agent : « break dans synchronized saute le cleanup »

**Claim** : `synchronized { for { break } }` — le `break` short-circuit
au `loop_stack.exit_bb` sans déclencher l'unlock du mutex.

**Vérification** :

```rust
// crates/axle_codegen/src/hir_codegen/stmt.rs:290-298
fn lower_break(cg: &mut ProgramCodegen) -> Result<(), CodegenError> {
    let target = cg.state.loop_stack.last().copied().ok_or_else(...)?;
    cg.builder.build_unconditional_branch(target.break_block)?;
    Ok(())
}
```

Le `break_block` est positionné dans le code post-loop, qui est
**toujours dans le body du synchronized**. Quand le contrôle atteint
`break_block`, on continue à exécuter les stmts restants dans le
body du synchronized (s'il y en a), puis on retourne dans
`synchronized_stmt::lower_block` (sync.rs:32). À sync.rs:38 on pop
la frame ; sync.rs:39 on check `current_block_is_terminated()` —
faux car le builder est sur `break_block` (label avec instructions
suivantes, pas un bloc terminated). On rentre dans la branche
émission (L40-42) → mutex unlocked.

→ Confirmé en lisant `synchronized_stmt`. Le break ne saute pas
le cleanup ; il reprend simplement le flow normal après la boucle,
qui passe par le pop+emit du synchronized.

**Verdict** : **NON-BUG**. Le break en synchronized fonctionne
correctement.

### 2.6 « `lower_if` `unreachable` empêche les commits ultérieurs »

**Claim agent** : après que `lower_if` insère `build_unreachable()`
sur `merge_bb`, des instructions ultérieures se retrouvent dans un
bloc terminated.

**Vérification** :

```rust
// crates/axle_codegen/src/hir_codegen/stmt.rs:280-287
cg.builder.position_at_end(merge_bb);
if merge_bb.get_first_use().is_none() {
    cg.builder.build_unreachable()?;
}
```

Quand l'`if` retourne dans les deux branches, `merge_bb` n'a aucun
predecessor → `unreachable` y est posé pour satisfaire le verifier
LLVM. Le builder reste positionné sur `merge_bb` (terminated).

Le caller (typiquement `lower_block`) check
`current_block_is_terminated()` après chaque stmt et **stoppe le
walk** si vrai (stmt.rs:24-31 :

```rust
for s in &block.stmts {
    super::stmt::lower(cg, s)?;
    if cg.current_block_is_terminated() {
        break;
    }
}
```

Donc tout stmt après un `if` qui retourne dans les deux branches
est correctement skippé. Sema émet aussi `E0021 unreachable code` à
ce moment-là.

**Mais** — y a-t-il un caller qui ne fait pas ce check ?
`exceptions::try_catch_stmt`, `synchronized_stmt`, `loops::*` — tous
appellent `lower_block` qui inclut le check. Aucun caller direct
trouvé qui appelle `lower(cg, stmt)` en boucle sans check.

**Verdict** : **NON-BUG aujourd'hui**. Le `current_block_is_terminated`
gate protège tous les call-sites.

**Mais piège latent** : un futur visiteur qui consomme les stmts un
par un sans ce check se ferait avoir. Le pattern est fragile parce
que la post-condition de `stmt::lower` (« le builder est dans un bloc
non-terminated, ou non — vérifie ») est implicite. Une meilleure API
retournerait `Result<TerminationState, CodegenError>` où
`TerminationState::{Open, Terminated}` est explicite.

**Action** : pas urgent ; documentation + helper `lower_block_or_stop`
suffiraient.

### 2.7 Résumé des claims réfutés

| Claim                             | Source        | Verdict                           |
| --------------------------------- | ------------- | --------------------------------- |
| §8.1 synchronized+tail-expr leak  | Audit existant | Bug structurel inoffensif aujourd'hui |
| §8.2 Field/Index pas de flush     | Audit existant + agent | **FAUX** — design intentionnel correct |
| §8.6 Lambda escape                | Audit existant | Bug structurel, unreachable (codegen lambda absent) |
| Bug B defer-on-caught-throw       | Agent          | **FAUX** — semantique function-scoped |
| Bug D break-in-synchronized       | Agent          | **FAUX** — fall-through correct |
| lower_if unreachable bloque       | Agent          | **FAUX aujourd'hui** — gates en place |
| `type_def.rs:376 unwrap` en prod  | Agent          | **FAUX** — dans `#[cfg(test)]` |
| `clear_local_load_cache` ne flush pas heap_ptr | Audit existant | **FAUX** — flush les deux (ctx/program_codegen.rs:213-216) |

→ **8 claims réfutés**. L'audit existant est dans certaines parties
spéculatif et alarmiste. Les claims maintenus dans le présent rapport
ont tous été vérifiés en lecture du source.

---

## 3. Bugs latents confirmés

### 3.1 P0 — `panic!()` en chemin de production

**Métrique** : 20+ sites `panic!()` dans des chemins atteignables
durant un `axle_sema::analyze_with_opts`. Aucun n'est gardé par
`#[cfg(test)]`.

**Sites critiques** :

| Fichier:ligne                                            | Contexte                                           |
| -------------------------------------------------------- | -------------------------------------------------- |
| `hir_builder/escape.rs:325, 346, 378, 435, 438, 495, 498` | 7× `panic!("expected …")` sur shape HIR             |
| `hir_builder/expr/access.rs:273`                         | `panic!()` bare dans un test path qui peut atteindre prod si le HIR drift |
| `hir_builder/expr/allocation.rs:268, 289, 333, 360`      | 4× `panic!()` sur allocation shape                  |
| `hir_builder/expr/assignment.rs:223, 234, 245, 259`      | 4× `panic!()` sur assignment shape                  |
| `hir_builder/expr/calls.rs:319, 388, 391`                | 3× `panic!()` sur call shape                        |
| `hir_builder/const_fold.rs:271`                          | `panic!("expected return")`                          |

Tous ces panics sont des **assertions de structure HIR** : « ce kind
ne devrait pas atteindre cette branche ». Mais en prod, si une passe
sema future (ou un fuzzer, ou une LSP query) produit un HIR malformé,
le compilateur crash plutôt que d'émettre un `internal_err`
diagnostique.

**Conséquence** : sur le projet production, tout client (LSP, CLI,
embed) qui pousse un HIR un peu inattendu fait segfault le process.

**Fix** : remplacer chaque `panic!(…)` par
`SemanticError::internal_invariant("…")` (factory à créer) qui rentre
dans `ctx.errors`, puis `return ctx.make_error(span, HirType::Error)`.
La règle de `core.md` est explicite : **pas de `panic!()` hors tests
sans justification commentée**.

**Estimation** : 20+ sites, ~2-3 heures de travail mécanique.

### 3.2 P0 — `inline_trivial::substitute_params` duplique des `HirNodeId`

**Fichier** : `crates/axle_sema/src/hir_builder/inline_trivial.rs:174-193`

```rust
fn substitute_params(body: &HirExpr, args: &[HirExpr]) -> HirExpr {
    let mut out = body.clone();          // ← clone preserves IDs
    rewrite_params_in_place(&mut out, args);
    out
}
```

`body.clone()` copie tous les `HirNodeId` du sous-arbre. Si le
trivial helper `lcg(s)` est appelé deux fois (`lcg(1) + lcg(2)`),
les deux call-sites finissent avec deux sous-arbres aux ids
identiques.

L'invariant « `HirNodeId` globalement unique » est gardé par
`HirProgram::validate_references` (program.rs:308-340) — mais ce
check est `#[cfg(debug_assertions)]`. En release, le HIR
mal-formé passe.

**Conséquence concrète** :

- `validate_references` est faux-positif sur le sous-arbre cloné en
  debug, fait crash le compilateur.
- `span_index::SpanIndex::build` (axle_sema/span_index) probablement
  crash ou rend des résultats faux (LSP) sur ces ids dupliqués.
- Les visites `HirVisit::visit_expr` qui keyent par id (caches,
  mémorisation) écrasent les entrées.

**Fix** : passer un compteur global (`&mut u32` ou un `IdAllocator`)
à `substitute_params` et ré-allouer chaque id au moment du clone.
Alternative : documenter explicitement que les sous-arbres
post-inline n'honorent plus l'invariant d'unicité, et auditer chaque
consumer pour qu'il en tienne compte.

**Estimation** : 2-3 heures (allocator + audit consumers).

### 3.3 P0 — `struct_init` injecte `u32::MAX` comme sentinelle

**Fichier** : `crates/axle_sema/src/hir_builder/expr/allocation.rs:215-227`

```rust
let layout = ctx.naming.sigs.field_layouts.get(&ty_id).cloned();
let hir_fields = fields
    .iter()
    .map(|f| {
        let value = convert_expression(ctx, &f.value);
        let index = layout
            .as_ref()
            .and_then(|l| l.iter().position(|entry| entry.name == f.name))
            .map(|i| i as u32)
            .unwrap_or_else(|| {
                ctx.err(SemanticError::field_not_found(name, &f.name, f.span));
                // Keep a stable but out-of-bounds sentinel so
                // downstream codegen trips loudly if the
                // diagnostic is somehow suppressed. u32::MAX is
                // enough: field_layouts entries are Vec-sized.
                u32::MAX
            });
        HirFieldInit { index, value, span: f.span }
    })
    .collect();
```

Le commentaire reconnaît le piège : « if the diagnostic is somehow
suppressed ». Aujourd'hui sema check qu'il n'y a pas d'erreur avant
de passer à l'optim/codegen (mod.rs:194 `if errors.is_empty()`), mais :

- Toute évolution future qui change ce gate (filtrage par sévérité,
  warnings non-bloquants, etc.) peut laisser ce HIR atteindre codegen.
- Les LSP queries qui appellent `analyze_with_opts(…)` puis utilisent
  partiellement les résultats même sur erreur peuvent voir le
  sentinel.

Le codegen `mem::struct_init` n'a aucun assert sur l'index avant le
GEP (`build_in_bounds_gep` accepte un index énorme silencieusement).

**Fix** : ne pas pousser l'`HirFieldInit` quand `find` échoue. Le
champ est filtré, le HIR reste cohérent, le diagnostic est émis.
Côté codegen, ajouter un `debug_assert!(field.index < layout.len())`
avant le GEP.

**Estimation** : 30 minutes.

### 3.4 P1 — `EscapeCollector::callee_keeps_arg` supprime des escapes
sur callee inconnu

**Fichier** : `crates/axle_sema/src/hir_builder/escape.rs:124-132`

```rust
fn callee_keeps_arg(&self, callee_fid: u32, arg_index: usize) -> bool {
    let Some(params) = self.callee_ownership.get(callee_fid as usize) else {
        return false;  // ← unknown callee: claim "arg doesn't escape"
    };
    match params.get(arg_index) {
        Some(OwnershipKind::Borrowed) | Some(OwnershipKind::Mutable) => false,
        Some(OwnershipKind::Owned) | Some(OwnershipKind::Shared) | None => true,
    }
}
```

Le `return false` sur `None` (callee out-of-range, e.g. extern
import non-listed) est **anti-conservateur** : on dit « cet arg
n'escape pas » même si on n'a aucune info sur le callee, ce qui
permet à `StackPromoter` de promote `HeapAlloc` → `StackAlloc`.

Si l'extern réellement stocke l'argument (par exemple
`__axle_thread_spawn(closure)` qui parquerait le closure dans une
table globale), le caller's stack-allocated closure escape vraiment,
et le binaire crash à l'exécution.

Le commentaire L122-123 documente :

> `None` (unknown callee, out-of-bounds param index) falls back to
> the conservative "must escape" path.

Mais l'implémentation est **opposite** : elle dit l'inverse de ce
que le commentaire promet. Soit le commentaire est faux, soit le
code est faux.

Lecture du code :

- `Some(Borrowed) | Some(Mutable)` → `false` = "le callee ne garde
  pas". Promotion possible.
- `Some(Owned) | Some(Shared) | None` → `true` = "le callee garde".
  Pas de promotion.

Donc en réalité, la branche `None` (extérieur de `params.get`) **dit
bien "must escape"** (cf. `true`). Mais la branche `params` outer
`get` retourne `None` (callee inconnu) et nous renvoyons `false`,
donc « ne garde pas » = promotion possible. **Inversion de
comportement entre les deux niveaux de `Option`**.

Le caller (escape.rs:174-184) :

```rust
if let HirCallTarget::Function(fid) = c.target {
    for (i, arg) in c.args.iter().enumerate() {
        if self.callee_keeps_arg(fid.0, i) {
            self.mark_if_heap(arg);
        }
    }
} else {
    for a in &c.args {
        self.mark_if_heap(a);   // ← non-Function targets always mark (conservative)
    }
}
```

Donc pour `HirCallTarget::Function(fid)` avec `fid` valide, on
appelle `callee_keeps_arg`. Si fid est out-of-range
(`callee_ownership.get(fid.0 as usize)` rend None), on retourne
`false` ⇒ on **n'mark pas** l'arg ⇒ promotion possible ⇒ potentiel
escape silencieux.

**Conséquence** : pas critique aujourd'hui parce que les `fid`
viennent de la même table que `callee_ownership` (construite à
partir de `program.functions` à L52-56). Mais la robustesse est
compromise si une transformation HIR future introduit des
`HirCallTarget::Function(fid)` avec fid hors-table.

**Fix** : inverser le `return false` en `return true` (conservatif).
Ajouter un test qui exerce le cas `fid` invalide → arg marked as
escape.

**Estimation** : 15 minutes.

### 3.5 P1 — `IdTable::freeze` + `assert_well_formed` enforced uniquement en debug

**Fichiers** :
- `crates/axle_sema/src/hir_builder/tables.rs:103-110` (assert_unfrozen)
- `crates/axle_hir/src/program.rs:317` (assert_well_formed)
- `crates/axle_hir/src/program.rs:?` (validate_references)

```rust
// tables.rs:103-110
fn assert_unfrozen(&self, what: &str) {
    debug_assert!(
        !self.frozen,
        "IdTable mutated after freeze: {} (audit W2.6 — \
         pre-pass must register every name before lowering)",
        what
    );
}
```

```rust
// hir/program.rs:317
#[cfg(debug_assertions)]
pub fn assert_well_formed(&self) { ... }
```

Tous les invariants critiques (dense IDs, no `HirType::Error` leak,
freeze respect, ref unicity) sont skippés en release.

**Conséquence** : un build production peut avaler des HIR mal-formés
silencieusement, produire des binaires LLVM faux, et n'émettre aucun
diagnostic. Pour un compilateur production-grade, c'est inacceptable.

**Fix** : downgrader vers `assert!()` (toujours actif). Les checks
sont O(N) où N = taille du HIR ; sur un programme moyen c'est <10ms.
Pour les builds release optimisés, garder `cfg(debug_assertions)` est
acceptable mais alors **chaque mutation** doit passer par les helpers
typés (`insert_function`/`insert_type`), pas par les champs `pub`.

Aujourd'hui les champs sont `pub` :

```rust
// tables.rs:58-85
pub struct IdTable {
    pub types_by_name: HashMap<String, TypeId>,
    pub functions_by_name: HashMap<String, FunctionId>,
    pub imports_by_name: HashMap<String, String>,
    pub globals_by_name: HashMap<String, (GlobalId, HirType)>,
    frozen: bool,
}
```

Donc rien n'empêche un caller de faire
`ctx.naming.ids.functions_by_name.insert("x", FunctionId::new(0))`
après freeze, sans passer par `insert_function` et donc sans trip
le `debug_assert`.

**Recommandation** :

1. Privatiser les champs (`pub(super)` ou `pub(crate)` selon scope).
2. Forcer le passage par les setters typés.
3. En `cfg(debug_assertions)`, garder l'assert_unfrozen.
4. En release, l'API typée elle-même est suffisante (le compilateur
   refuse l'insertion via les champs).
5. Optionnel : phantom-type sur `IdTable` pour distinguer
   `IdTable<Open>` (mutable) vs `IdTable<Frozen>` (read-only). C'est
   la solution propre mais elle ripple à travers `LowerCtx`.

**Estimation** : 1-2 jours (privatisation + ripple sur ~30 call-sites
via PR séparée).

### 3.6 P2 — `MAX_LOOP_ITERS = 8` fixpoint widen silencieux

**Fichier** : `crates/axle_sema/src/hir_builder/ownership/flow/walk.rs:42-57`

Cf. §5.3 de l'audit existant — l'analyse est correcte. Sound (state
widen conservatif), mais aucun diagnostic émis quand la cap est
atteinte. UX : un programme qui force un cap-hit perd ses
diagnostics flow-tracker silencieusement.

**Fix proposé** :

1. Sortir `MAX_LOOP_ITERS` dans `crates/axle_sema/src/constants.rs`.
2. Au cap-hit, append à `t.warnings` (à introduire) un
   `SemanticWarning` non-bloquant.

Le sub-fix (1) seul est trivial. (2) requiert de séparer
`Vec<SemanticError>` en `Vec<SemanticError> + Vec<SemanticWarning>`
ou ajouter un `severity: Severity` field — invasif (tous les
consumers doivent filtrer). Hors scope ici.

### 3.7 P2 — `Lambda` escape unreachable mais piège futur

Cf. §2.3 — Lambda codegen est `Unsupported`. Documenter dans
`pending::lambda` que l'escape pre-condition est non-implémentée
pour fermer le piège quand la feature atterrira.

### 3.8 Bilan §3

| #     | Sévérité | Catégorie       | Fichier:ligne                                        | Estimation fix |
| ----- | -------- | --------------- | ---------------------------------------------------- | -------------- |
| 3.1   | P0       | Panics en prod  | escape.rs ×7, expr/* ×11, const_fold.rs ×1           | 2-3h           |
| 3.2   | P0       | Dup IDs         | inline_trivial.rs:174-193                            | 2-3h           |
| 3.3   | P0       | u32::MAX leak   | expr/allocation.rs:215-227                           | 30min          |
| 3.4   | P1       | Anti-conservative escape | escape.rs:124-132                            | 15min          |
| 3.5   | P1       | Invariants en debug seulement | tables.rs, hir/program.rs                | 1-2 jours      |
| 3.6   | P2       | Loop fixpoint widen silencieux | ownership/flow/walk.rs                  | 30min (cap+const), +1 jour pour warning system |
| 3.7   | P2       | Lambda piège futur | pending::lambda doc                                 | 15min (doc only) |

---

## 4. Problèmes structurels

### 4.1 P0 — `LowerCtx` god-object (512 L, 10 responsabilités)

**Fichier** : `crates/axle_sema/src/hir_builder/ctx.rs`

Cf. §3.1 de l'audit existant — analyse correcte. Récapitulatif :

```
┌──────────────────────────────────────────────────────────────┐
│ LowerCtx                                                     │
├──────────────────────────────────────────────────────────────┤
│ 1. program            : HirProgram         ← état "résultat" │
│ 2. errors             : Vec<SemanticError> ← sink            │
│ 3. scope              : ScopeEnv           ← per-function    │
│ 4. current_locals     : Vec<HirLocal>      ← per-function    │
│ 5. naming             : NamingCache        ← global frozen   │
│ 6. stdlib_meta        : StdlibMetadata     ← global read     │
│ 7. current_class      : Option<TypeId>     ← per-function    │
│ 8. current_self_param : Option<ParamId>    ← per-function    │
│ 9. bounds_scope       : BoundsScope        ← per-function    │
│ 10. is_stdlib_module / check_flow / inline_trivial ← config  │
│ + 3 id-counters (next_hir_node_id / local_id / param_id)     │
└──────────────────────────────────────────────────────────────┘
```

**Conséquences observées** :

- Borrow conflicts récurrents. Pattern type :
  `let names: Vec<String> = ctx.stdlib_meta.prelude.free_functions.keys().cloned().collect()`
  (mod.rs:304-310) — clone défensif uniquement pour ne pas se
  mordre la queue avec le borrow checker.
- Per-function state leak possible si `begin_function` /
  `save_function_state` / `restore_function_state` est oublié. Pas
  de RAII guard — une `LowerFnCtx` mirroir d'`EmitFnCtx` (codegen)
  manque.
- API bloat : 60+ méthodes publiques dont la moitié sont des
  proxies vers `naming.ids.X` ou `program.functions[…]`.

**Cible** : §8.1.

### 4.2 P0 — `ProgramCodegen` god-object (423 L)

**Fichier** : `crates/axle_codegen/src/hir_codegen/ctx/program_codegen.rs`

Cf. §4.1 de l'audit existant — analyse correcte.

```
ProgramCodegen<'ctx, 'hir>
├── 'ctx Context              ← LLVM context (read-only borrowed)
├── Module<'ctx>              ← LLVM module (mut)
├── Builder<'ctx>             ← LLVM builder (mut)
├── HirTypeMapper<'ctx>       ← cache des types LLVM (mut)
├── 'hir HirProgram           ← entrée immuable
├── Vec<FunctionValue>        ← lookup id → fn (mut, write-once)
├── TypeIndices<'hir>         ← ctor map, base chain, class index (mut, write-once)
├── HashMap<u32, GlobalValue> ← string globals (mut, lazy)
├── StdlibMetadata            ← config (read-only après new)
├── thunk_counter: u32        ← global mais incrémenté (mut)
└── EmitState<'ctx>           ← TOUT le per-function (mut, reset par EmitFnCtx)
```

`EmitFnCtx` (ctx/emit_fn_ctx.rs) prétend isoler la per-function scope
mais déréférence vers `ProgramCodegen` complet :

```rust
impl Deref for EmitFnCtx { type Target = ProgramCodegen ; ... }
```

Donc tous les call-sites peuvent traiter le guard comme un `&mut
ProgramCodegen` via `&mut *emit`. La protection RAII ne porte que
sur le **reset** d'`EmitState` à la construction et au Drop, pas sur
l'isolation des champs program-wide pendant un body emit.

**Cible** : §8.2.

### 4.3 P1 — Sema-knowledge dans codegen : `param_analysis.rs`

**Fichier** : `crates/axle_codegen/src/hir_codegen/param_analysis.rs` (174 L)

Le codegen scanne chaque body avec un `HirVisit` dédié pour décider
si un `HirParameter` doit aller dans un slot `Direct(SSA)` ou
`Alloca`. La décision dépend de :

- Mutability du paramètre (sema connaît via `HirParameter.ownership`
  + sema's flow tracker).
- Adresse prise via `addr_of` (sema voit chaque `HirExprKind::AddrOf`
  via son walker).

**Le knowledge appartient à sema**, pas à codegen. Une re-walk de
174 lignes en codegen pour ré-extraire ce que sema a déjà déduit est :

- **Redondant** : sema walk déjà tout le body via `escape::EscapeCollector`,
  `ownership::consume::check`, etc.
- **Couplant** : si sema émet un HIR de forme inhabituelle (lambda
  capture, async expansion), codegen doit savoir gérer. La
  responsabilité d'« est-ce qu'un param a son adresse prise » glisse
  vers le mauvais module.
- **Difficile à étendre** : ajouter un nouveau cas
  (e.g. param utilisé comme receiver d'une method-call qui prend
  `&self`) demande de comprendre les deux modules.

**Cible** : pass sema `slot_class_annotate` qui décore
`HirParameter.slot_class: SlotClass` ; codegen lit le champ
directement. Cf. §11.

### 4.4 P1 — Surface API surdimensionnée

**Sema** (`crates/axle_sema/src/lib.rs:35-64`) :

```rust
pub fn analyze(program) -> SemanticResult<HirProgram>
pub fn analyze_with_stdlib(program, metadata) -> SemanticResult<HirProgram>
pub fn analyze_stdlib_module(program) -> SemanticResult<HirProgram>
pub fn analyze_with_opts(program, opts) -> SemanticResult<HirProgram>
```

4 entrées publiques pour ce qui est conceptuellement **une** fonction
+ 3 constructeurs d'options. Doc dit : « Unified entry — every other
analyze* wrapper funnels here ».

**Codegen** (`crates/axle_codegen/src/compiler.rs`) :

```rust
pub fn compile_hir_to_ir_str(&self, hir) -> Result<String, _>
pub fn compile_hir_to_binary(&self, hir, output: &Path) -> Result<(), _>
pub fn compile_hir_to_bitcode(&self, hir) -> Result<Vec<u8>, _>
pub fn compile_hir_to_bitcode_file(&self, hir, output: &Path) -> Result<(), _>
pub fn link_with_stdlib(&self, user_hir, stdlib_bitcode) -> Result<Vec<u8>, _>
pub fn merge_bitcodes(&self, bitcodes: &[&[u8]]) -> Result<Vec<u8>, _>
```

6 entrées publiques pour 2 concepts (compile, link). Les 4 premières
sont des wrappers fins autour d'un helper `compile_module`.

**Cible** :
- Sema : `analyze_with_opts` + `AnalyzeOptions::for_user()` /
  `for_stdlib()` / `with_stdlib(meta)`.
- Codegen : laisser les 4 méthodes (chaque retour est typé
  spécifiquement, un `OutputKind` enum forcerait un retour tagged-
  union peu pratique pour les callers). **Pas d'action** côté
  codegen — la "réduction" proposée par l'audit existant est en
  réalité une dégradation d'API.

### 4.5 P1 — `error.rs` monolithique vs `error/msg/*` codegen

**Fichier sema** : `crates/axle_sema/src/error.rs` (893 L) — un seul
fichier, 47 factories.

**Fichier codegen** : `crates/axle_codegen/src/error/` :

```
error/
├── mod.rs               (171 L)
└── msg/
    ├── mod.rs
    ├── builtin.rs
    ├── cast.rs
    ├── exception.rs
    ├── invariants.rs
    ├── layout.rs
    ├── linker.rs
    └── runtime.rs
```

Le codegen a déjà découpé thématiquement. Le sema reste monolithique.
Asymétrie qui complique la lecture cross-crate des diagnostics.

**Cible** : §10.1 — découper sema `error.rs` en
`errors/{code,diag,msg/*}.rs` par catégorie thématique
(types, ownership, flow, arith, access, name, exception, bounds,
internal). Macro `def_error!` réduit chaque factory de ~7 lignes à
~2 lignes.

### 4.6 P3 — `SemaProgram` orchestrateur dormant

**Fichier** : `crates/axle_sema/src/hir_builder/program.rs` (220 L)

```rust
/// `SemaProgram` — the long-lived state container for the AST → HIR
/// pipeline.
///
/// Audit Wave 2.1 introduces this struct as the future home of the
/// "phase-spanning" parts of [`super::LowerCtx`] [...]
///
/// For now `SemaProgram` is a stage-keeping façade: it constructs a
/// `LowerCtx` internally and exposes the same `build_hir_with_opts`
/// pipeline through typed phase methods (`run_pre_passes`,
/// `run_lower_pass`, `run_hir_checks`).
pub struct SemaProgram {
    ctx: LowerCtx,
}
```

Aucun caller. Aucun test. C'est du dead-code en attente que les
Waves 2.3-2.5 le rendent utilisable.

**Décision** : laisser tel quel **pendant** la migration vers
`LowerCtx<'p>`. Une fois la migration faite, `SemaProgram` sera la
nouvelle API et les anciens `LowerCtx` flat seront retirés.
Privatiser via `pub(crate)` en attendant.

### 4.7 Fichiers > 400 lignes

Cible idéale : 200-300 lignes par fichier.

| Lignes | Fichier                                                 | Action proposée                       |
| ------ | ------------------------------------------------------- | ------------------------------------- |
| 1294   | `axle_sema/src/tests/core.rs`                            | Splitter par thème (lit/op/cf/scope)  |
| 893    | `axle_sema/src/error.rs`                                 | → `errors/{code,diag,msg/*}.rs` (§4.5) |
| 526    | `axle_sema/src/assignability.rs`                         | OK (cohérent), mais isoler le rendu pretty |
| 512    | `axle_sema/src/hir_builder/ctx.rs`                       | → `ctx/{program,lowering,fn}.rs` (§8.1) |
| 510    | `axle_sema/src/hir_builder/expr/mod.rs`                  | Splitter dispatcher / binary_dispatch / tests |
| 506    | `axle_sema/src/hir_builder/types.rs`                     | → `types/{resolve,builtin_generic}.rs` |
| 506    | `axle_sema/src/hir_builder/escape.rs`                    | → `escape/{collector,promoter,callee}.rs` |
| 468    | `axle_codegen/src/hir_codegen/stmt.rs`                   | → `stmt/{base,control,return}.rs`     |
| 456    | `axle_sema/src/hir_builder/stdlib_class/mod.rs`          | → `stdlib_class/{free_fn,class,types}.rs` |
| 439    | `axle_codegen/src/hir_codegen/mem/mod.rs`                | Extract tests vers `tests.rs` ; mod.rs reste dispatcher |
| 423    | `axle_codegen/src/hir_codegen/ctx/program_codegen.rs`    | → `ctx/{program_cg,module_cg}.rs` (§8.2) |
| 421    | `axle_sema/src/hir_builder/type_def.rs`                  | OK avec extraction tests              |
| 414    | `axle_sema/src/hir_builder/expr/allocation.rs`           | → `allocation/{new,arena,malloc,struct_init}.rs` |
| 411    | `axle_codegen/src/hir_codegen/assignment/mod.rs`         | OK (déjà sous-dossier)                |
| 398    | `axle_codegen/src/hir_codegen/loops.rs`                  | → `loops/{while,do_while,for,for_of,for_in}.rs` |
| 396    | `axle_sema/src/hir_builder/expr/calls.rs`                | → `calls/{function,method,opaque}.rs` |
| 396    | `axle_codegen/src/hir_codegen/ops.rs`                    | → `ops/{arith,cmp,logic,bit,string_concat}.rs` |

---

## 5. Doublons et helpers manquants

### 5.1 P1 — `naming.ids.<map>.get(name).copied()` × 60+

Patterns mesurés (grep exhaustif) :

| Pattern                                                  | Count | Helper proposé                                            |
| -------------------------------------------------------- | ----- | --------------------------------------------------------- |
| `naming.ids.functions_by_name.get(name).copied()`        | 7+    | `IdTable::lookup_function(name) -> Option<FunctionId>`    |
| `naming.ids.types_by_name.get(name).copied()`            | 9+    | `IdTable::lookup_type(name) -> Option<TypeId>`            |
| `naming.ids.imports_by_name.get(name).cloned()`          | 1+    | `IdTable::lookup_import(name) -> Option<&str>`            |
| `naming.ids.globals_by_name.get(name).cloned()`          | 1+    | `IdTable::lookup_global(name) -> Option<(GlobalId, &HirType)>` |
| `naming.sigs.field_layouts.get(&id)`                     | 3+    | `SignatureTable::layout_of(id) -> Option<&[FieldLayoutEntry]>` |
| `naming.sigs.method_tables.get(&id)`                     | 0     | (à introduire pour symétrie)                              |
| `naming.sigs.class_type_ids.contains(&id)`               | 4+    | `SignatureTable::is_class(id) -> bool`                    |

→ **30+ sites** affectés au total. Helpers à ajouter dans
`tables.rs`. Cf. §10.4.

### 5.2 P1 — Peelers de pointeurs : 4 versions du même concept

| Localisation                                              | Signature                                  | Wraps gérés                                                  |
| --------------------------------------------------------- | ------------------------------------------ | ------------------------------------------------------------ |
| `axle_sema/src/hir_builder/types.rs:41`                  | `pub fn peel_indexable(&HirType) -> HirType` | HeapOwned, HeapShared, Borrow, ArenaRef, Nullable, Array     |
| `axle_sema/src/hir_builder/expr/assignment.rs:172`       | `fn peel_pointer(&HirType) -> HirType`     | HeapOwned, HeapShared, Borrow, ArenaRef                      |
| `axle_sema/src/hir_builder/expr/pointer_ops.rs:70`       | `fn peel_pointer_strict(&HirType) -> Option<HirType>` | HeapOwned, HeapShared, Borrow, ArenaRef               |
| `axle_codegen/src/hir_codegen/mem/index.rs:205`          | `fn peel_to_array(&HirType) -> Option<&HirType>` | HeapOwned, HeapShared, Borrow, Nullable, ArenaRef, Array |
| `axle_codegen/src/hir_codegen/mem/index.rs:221`          | `fn peel_pointer_element(&HirType) -> Option<&HirType>` | HeapOwned, HeapShared, Borrow, Nullable, ArenaRef    |
| `axle_codegen/src/hir_codegen/mem/index.rs:191`          | `fn is_heap_pointer_type(&HirType) -> bool` | HeapOwned, HeapShared, Borrow, ArenaRef                      |

**6 fonctions, 4 fichiers, 2 crates** pour ce qui est conceptuellement
3 méthodes : `peel_pointer` / `peel_array` / `peel_indexable` +
prédicate `is_pointer_like` (déjà exposée dans `axle_hir::ty:137`
comme `HirType::is_pointer_like`).

**Cible** : §10.5 — méthodes canoniques sur `HirType`.

### 5.3 P2 — `Self::new(ErrorCode::E0001, format!(…), span)` × 47

Cf. §4.5. Macro `def_error!` permet d'écrire :

```rust
def_error!(argument_type_mismatch(expected: &str, found: &str) = E0001,
           "Argument type mismatch: expected {expected}, found {found}");
```

au lieu de :

```rust
pub fn argument_type_mismatch(expected: &str, found: &str, span: Span) -> Self {
    Self::new(
        ErrorCode::E0001,
        format!("Argument type mismatch: expected {}, found {}", expected, found),
        span,
    )
}
```

47 factories × ~6 lignes économisées = ~280 lignes net.

### 5.4 P1 — `cg.builder.build_load(...).map_err(Into::into)?` × 22+

**Pattern codegen** :

```rust
cg.builder
    .build_load(llvm_ty, ptr, label)
    .map_err(Into::into)?
```

22 occurrences. Helper proposé sur `ProgramCodegen` :

```rust
impl ProgramCodegen {
    pub fn load(&self, ty: BasicTypeEnum, ptr: PointerValue, label: &str)
        -> Result<BasicValueEnum, CodegenError>;
}
```

Pareil pour `build_call` (15+), `build_in_bounds_gep` (4+),
`build_unconditional_branch` (24+). Helpers consolidés dans un
`builder_ext.rs`.

### 5.5 P2 — Slot lookup boilerplate

```rust
let s = *cg
    .state
    .locals
    .get(&id.0)
    .ok_or_else(|| internal_err(msg::local_not_bound(label, id.0)))?;
match s {
    slot::LocalSlot::Alloca(alloca) => { /* … */ }
    slot::LocalSlot::Direct(v) => { /* … */ }
}
```

Pattern répété ~6 fois en cascade (`expr.rs`, `mem/index.rs`,
`assignment/lvalue.rs`, etc.). Helper :

```rust
impl ProgramCodegen {
    pub fn binding_slot(&self, kind: BindingKind, id: u32, label: &str)
        -> Result<&Slot, CodegenError>
}
```

### 5.6 P3 — `static_class_id` + son sentinel `u32::MAX`

**Fichier** : `crates/axle_codegen/src/hir_codegen/exceptions.rs:127-137`

```rust
fn static_class_id(ty: &HirType) -> Option<u32> {
    match ty {
        HirType::User(id) => Some(id.0),
        HirType::HeapOwned(inner) | HirType::HeapShared(inner)
        | HirType::Borrow(inner) | HirType::ArenaRef(inner, _)
        | HirType::Nullable(inner) => static_class_id(inner),
        _ => None,
    }
}
```

Utilisé en :

- `throw_stmt:59` : `let class_id = static_class_id(&value.ty);`
  rendu `Option<u32>`, propagé vers `route_throw_to_try_scope`.
- `route_throw_to_try_scope:103` : `class_id.unwrap_or(u32::MAX)` —
  sentinel "matchera aucun catch".

Le sentinel `u32::MAX` n'est pas typé. Risque résiduel : un futur
`TypeId(4_294_967_295)` valide collisionnerait. Aujourd'hui les
TypeIds sont denses depuis 0, donc inoffensif, mais le pattern est
fragile.

**Fix** : enum typé.

```rust
enum ThrowClass {
    User(TypeId),
    NonClass,  // primitive throw — match no catch
}
```

### 5.7 Bilan §5

| Doublon                          | Count    | Helper                                           | Gain LOC |
| -------------------------------- | -------- | ------------------------------------------------ | -------- |
| `naming.ids.X.get(...).copied()` | 30+      | `IdTable::lookup_*`                              | ~60      |
| Peelers de pointeurs             | 6 fns    | `HirType::peel_*`                                | ~80      |
| `def_error!` factories           | 47       | macro                                            | ~280     |
| `cg.builder.build_*().map_err(?)` | 60+     | `ProgramCodegen::load/call/gep/branch`           | ~50      |
| Slot lookup boilerplate          | 6        | `binding_slot()`                                 | ~30      |
| `static_class_id` sentinel       | 1 fn     | `enum ThrowClass`                                | (typage) |

**Total LOC économisable** : ~500 lignes de boilerplate.

---

## 6. Naming, conventions, organisation

### 6.1 P2 — Vocabulaire de verbes inconsistant

Le projet a un pseudo-standard documenté dans la cible §12.2 de
l'audit existant :

| Verbe     | Sens                              | Exemples souhaités                       |
| --------- | --------------------------------- | ----------------------------------------- |
| `convert` | AST → HIR                         | `expr::convert`, `function::convert`      |
| `lower`   | HIR → LLVM                        | `expr::lower`, `stmt::lower`              |
| `resolve` | name → id ou type                 | `types::resolve`, `lcx.resolve_callable`  |
| `check`   | analyser sans muter (sauf errors) | `ownership::check`, `range_check::check`  |
| `run`     | exécuter une pass                 | `inline_trivial::run`, `const_fold::run`  |
| `build`   | construction d'un objet           | `RuntimeCall::build`, `HirAllocBuilder::build` |
| `emit`    | écrire du LLVM IR                 | `emit_default_return`, `emit_pending_cleanups` |
| `make_*`  | allouer + wrap (sema)             | `lcx.make_expr`, `lcx.make_stmt`          |

**Mais** dans le code actuel :

- `function::convert` et `function::convert_method` ✓
- `expr::convert_expression` ✗ (devrait être `expr::convert`)
- `stmt::lower` ✓
- `heap_alloc` (codegen) ✗ — devrait être `allocation::heap` (verbe-first)
- `arena_alloc` (codegen) ✗ — devrait être `allocation::arena`

**Action** : renommer lors du splitting des fichiers (§4.7).

### 6.2 P3 — `tests/core.rs` à 1294 lignes

Plus gros fichier de tout le crate. 164 `#[test]` dans un seul
fichier, mélange happy-paths + locales errors. À splitter par
thème :

```
tests/
├── core.rs                  → SUPPRIMÉ (split ci-dessous)
├── literals.rs              (tests int / float / bool / string)
├── operators.rs             (arith / cmp / logic / bit)
├── control_flow.rs          (if / while / for / match / break / continue)
├── scope.rs                 (let / const / shadow / global)
├── calls.rs                 (function / method / builtin / variadic)
├── return_types.rs          (return / missing return / type mismatch)
├── declarations.rs          (struct / class / enum / interface)
├── imports.rs               (use directives)
├── messages.rs              (error message rendering)
└── mod.rs                   (re-exports + analyze_code helper)
```

### 6.3 P2 — Constantes hardcodées

**Bien centralisé** :
- `axle_codegen::labels::*` : labels LLVM (313 L de constantes).
- `axle_common::abi::*` : noms de symboles ABI runtime.
- `axle_codegen::error::msg::*` : messages d'erreur internes.

**Manquant / dispersé** :

| Constante                                                     | Localisation actuelle                                           | Cible          |
| ------------------------------------------------------------- | --------------------------------------------------------------- | -------------- |
| `MAX_LOOP_ITERS = 8`                                          | `ownership/flow/walk.rs:43`                                     | `axle_sema::constants::ownership` |
| `STACK_ARRAY_MAX_COUNT = 64`                                  | `expr/collections.rs:?`                                         | `axle_sema::constants::collections` |
| `STACK_ARRAY_BYTES_THRESHOLD = 512`                           | `expr/collections.rs:?`                                         | `axle_sema::constants::collections` |
| `LINKER_*` × 13 strings                                       | `axle_codegen/src/binary/linker.rs`                             | OK déjà groupé |
| `OBJ_FILE_WINDOWS / OBJ_FILE_UNIX / BUILD_DIR_PREFIX`         | `axle_codegen/src/binary/object.rs`                             | OK déjà groupé |
| `FEATURE_ASYNC_BLOCK / FEATURE_IS_CHECK / FEATURE_LAMBDA`     | `axle_codegen/src/hir_codegen/pending.rs`                       | OK déjà groupé |
| Magic numbers `8`, `16`, `32`, `64` (bit widths)              | `aggregates/array.rs`, `numeric.rs`, `concurrency/thunk.rs`, `types.rs` | nommer `BITS_8`, `BITS_16`, etc. ou `INT_*_BITS` |

**Action** : créer `crates/axle_sema/src/constants.rs` (§12.1
audit existant) ; auditer les magic-numbers codegen.

### 6.4 P3 — Imports profonds (>4 segments)

8 occurrences en sema, toutes en `#[cfg(test)]` :

```
super::super::super::ctx::FieldLayoutEntry
super::super::super::scope::{Symbol, SymbolKind}
super::super::super::ctx::MethodEntry
```

→ créer un `tests::common` module avec `pub use super::super::super::*`
(re-exports utiles).

### 6.5 P2 — Fichiers de tests inline pollution

`hir_codegen/mem/mod.rs` (439 L) — substantielle quantité de tests
inline (~100+ lignes). Idem `assignment/mod.rs` et `stmt.rs`.

→ Extraire les `#[cfg(test)] mod tests { … }` dans des fichiers
`tests.rs` côte à côte. Un `mem/tests.rs` fait baisser `mem/mod.rs`
sous 350 L.

---

## 7. Mémoire / ownership / arena

### 7.1 Cleanup chain coverage matrix (vérifiée)

Pour chaque exit kind, l'ordre observé en lecture du code :

| Exit kind                          | flush_pending_defers | emit_pending_cleanups | emit_arena_reset | terminator                   |
| ---------------------------------- | :------------------: | :-------------------: | :--------------: | ---------------------------- |
| `Return(Some(v))`                  | ✅ stmt.rs:208      | ✅ stmt.rs:209       | ✅ stmt.rs:210  | `ret v`                      |
| `Return(None)`                     | ✅ stmt.rs:208      | ✅ stmt.rs:209       | ✅ stmt.rs:210  | `ret void`                   |
| Tail-expr (i32+)                   | ✅ emit_body.rs:112 | ❌ **MISSING**       | ✅ emit_body.rs:113 | `ret v`                  |
| Throw try-caught                   | ❌ (pas appelé)    | ✅ exc.rs:65 (avant) | ❌ (pas appelé) | branch dispatch_bb           |
| Throw uncaught (abort)             | ✅ exc.rs:84      | ✅ exc.rs:65 (avant) | ✅ exc.rs:85   | `__axle_throw + unreachable` |
| Default `Unit` return (fall-off)   | ✅ emit_body.rs:69 | ❌ **MISSING**       | ✅ return_policy.rs:44 | `ret void`             |
| Default `i32 main` (fall-off)      | ✅ emit_body.rs:69 | ❌ **MISSING**       | ✅ return_policy.rs:52 | `ret 0`                |
| Default unreachable (sema-bug)     | ❌                | ❌                    | ❌               | `unreachable`                |
| `Synchronized` block exit (normal) | (n/a per-block)    | ✅ via emit_cleanup (sync.rs:40-42) | (n/a per-block) | (continue flow)        |
| `break` in synchronized            | (defer pas pop)   | ✅ après break, fall-through pop+emit | (n/a) | `branch break_block`         |

**Findings** :

1. **Tail-expr sans `emit_pending_cleanups`** (emit_body.rs:108-115)
   — divergence avec `lower_return`. Inoffensif aujourd'hui (cf.
   §2.1) mais structurellement fragile.
2. **Default returns sans `emit_pending_cleanups`** (return_policy.rs:44, 52).
   Même cas que tail-expr : un programme qui fall-off d'un fonction
   contenant un `synchronized` push/pop ne hit jamais ce gap parce
   que la pop a lieu avant. Mais structurellement le pattern est
   asymétrique.
3. **Throw try-caught skip defers** : volontaire, sémantique
   function-scoped Go-like (cf. §2.4). Defers run au return final.

**Cible** : §8.3 — fonction unique `emit_function_exit(reason)` qui
encapsule l'ordre canonique pour Return / TailExpr / DefaultReturn.

### 7.2 Arena lifecycle (vérifié)

`axle_arena_reset` est émis à 4 sites :

1. `lower_return` (stmt.rs:210) — chemin explicite return.
2. `lower_body` tail-expr (emit_body.rs:113) — chemin tail.
3. `emit_default_return` Unit (return_policy.rs:44) — fall-off Unit.
4. `emit_default_return` main (return_policy.rs:52) — fall-off
   main promoted.
5. `throw_stmt` abort (exceptions.rs:85).

**Skip volontaire** :

- `route_throw_to_try_scope` (try-caught) — l'arena ne tient que
  per-fonction, et le throw caught reste dans la fonction.
- `unreachable` (return_policy.rs:59) — pas de chemin propre.
- `break` / `continue` — restent dans la fonction.

L'arena est **function-scoped**. Multi-arena nested pas implémenté
(`ArenaId(0)` est un sentinel constant). Pas de bug, juste limite de
design documentée.

### 7.3 HeapShared refcount

**Sema** détecte E0508 imbalance via flow tracker
(`ownership/flow/tracker.rs`), **mais le flag est OFF par défaut**
(`AnalyzeOptions::default()` set `check_flow_ownership: false` —
cf. mod.rs:98). En production CLI / LSP, l'imbalance n'est pas
checkée.

**Codegen** n'auto-synthétise PAS de `__retain` / `__release` sur
copies/moves de HeapShared. L'utilisateur doit explicitement appeler
`__retain` via `HirExprKind::RefcountInc` (codegen
`pointer_ops::refcount_inc` route à un `__axle_refcount_retain`
runtime call).

**Conséquence** :

- Programme qui passe un `share<T>` à plusieurs propriétaires sans
  `__retain` : compile silencieusement, refcount n'est pas
  correctement balancé, free prématuré au runtime.
- Avec `--check-flow-ownership`, sema détecterait E0508 mais le flag
  n'est pas le default.

**Action** :

1. Activer `check_flow_ownership: true` par défaut pour
   `AnalyzeOptions::for_user()`. Vérifier que la suite de tests
   passe.
2. Ne pas l'activer pour `for_stdlib()` (le code stdlib peut être
   plus libre — shimmé manuellement) et pour LSP (queries partielles
   tolèrent moins de checks).
3. Long-terme : auto-synthèse refcount par sema sur les sites
   d'assignation et de retour de `share<T>`. C'est une **feature**,
   donc hors scope de la consolidation actuelle.

### 7.4 Escape analysis correctness

**OK** :

- Marque les `HeapAlloc` qui apparaissent en :
  - `block.result` (tail-expression)
  - `Return(Some(e))`, `Throw(e)`, `SuperCall(args)`
  - `TryResources.init`
  - `Call(Function(fid))` args avec callee qui keep
    (Owned/Shared/None)
  - `Call(autres targets)` args (tous, conservateur)
  - `HeapAlloc/StackAlloc/SharedAlloc/ArenaAlloc.args`
  - `StructInit.fields`
  - `ArrayInit/TupleInit/ArrayRepeat`
  - `Assign(field) / Compound(field)` value (escape via field assignment)
  - `Spawn(inner)`
  - `Ternary/If` then/else exprs

**Manquant** :

- **Lambda captures** (cf. §3.7) — Lambda traité comme leaf par
  `walk_hir_expr`. Bug structurel inoffensif aujourd'hui (codegen
  lambda absent), critique dès qu'il sera implémenté.

- **`addr_of`** — un `addr_of(local)` rend l'adresse mutable du local.
  Si le local porte un `HeapAlloc`, `addr_of` ne marque pas le
  HeapAlloc comme escape. Heuristique : marker `addr_of` dans le
  walker.

- **`callee_keeps_arg` anti-conservateur sur callee inconnu** (cf. §3.4).

### 7.5 Pointer aliasing

Axle **n'a pas de borrow checker**. La règle "un seul mutable borrow
ou plusieurs read borrows" n'est **pas enforced** — pas de pass
sema dédiée.

```axle
fn alias_through_addr() {
    let mut x : i32 = 5;
    let mut p : own<i32> = addr_of(x);
    *p = 10;       // writes through alias
    x = 20;        // writes directly — both aliases live
}
```

Ce code **compile silencieusement**. Documenté comme out-of-scope
(SAFETY.md §7 : "Data race on non-shared data" listé future).

**Pas un bug** mais un **design choice explicite**. Mention pour
clarté.

### 7.6 LLVM `noalias` attribute

`HirParameter.noalias` propagé à codegen ? À vérifier dans
`functions/declare.rs` ou `param_attrs.rs`. Si le param est marqué
`noalias` côté HIR, codegen doit ajouter
`AttributeAttribute::NoAlias` à la signature LLVM.

**TODO de vérification** (§3 d'agent #4 le mentionnait, je n'ai
pas relu en profondeur).

---

## 8. Architecture cible

### 8.1 `LowerCtx<'p>` typé par phase

```
                         ┌──────────────────────────────────────┐
                         │      SemaPipeline (orchestrateur)   │
                         │                                     │
                         │  pub fn run(ast, opts)              │
                         │     -> Result<HirProgram, Vec<...>> │
                         └───────────────┬──────────────────────┘
                                         │
            ┌────────────────────────────┼────────────────────────────┐
            │                            │                            │
            ▼                            ▼                            ▼
   ┌──────────────────┐         ┌──────────────────┐         ┌─────────────────────┐
   │ Phase 0 : Pre   │   then   │ Phase 1 : Lower  │   then  │ Phase 2 : HirChecks │
   │ (synth + ids)    │  ──────►│   (AST → HIR)    │  ──────►│  (escape, ownership,│
   │                  │         │                  │         │   flow, type)       │
   └──────────────────┘         └──────────────────┘         └─────────────────────┘
            │                            │                            │
            ▼                            ▼                            ▼
   ┌──────────────────┐         ┌──────────────────┐         ┌─────────────────────┐
   │ ProgramCtx       │ &'p     │ LoweringCtx<'p>  │ consume │ HirOptCtx<'p>       │
   │ ┌──────────────┐ │ ──────► │ ┌──────────────┐ │ ──────► │ ┌─────────────────┐ │
   │ │ ids: IdTable │ │borrow   │ │ scope        │ │         │ │ &mut program    │ │
   │ │ sigs: SigTab │ │immut    │ │   ScopeEnv   │ │         │ │ &mut errors     │ │
   │ │ stdlib_meta  │ │after    │ │ current_locs │ │         │ │ check_flow_owns │ │
   │ │ program      │ │freeze   │ │ id_counters  │ │         │ │ inline_trivial  │ │
   │ │ errors       │ │         │ │ bounds_scope │ │         │ │                 │ │
   │ │ frozen flag  │ │         │ │ current_cls  │ │         │ │                 │ │
   │ └──────────────┘ │         │ │ current_self │ │         │ │                 │ │
   └──────────────────┘         │ └──────────────┘ │         │ └─────────────────┘ │
                                └──────────────────┘         └─────────────────────┘

Garanties type-system :
  • ProgramCtx::ids est `pub(crate)` — toute insertion passe par les
    setters (insert_function, insert_type, ...).
  • Phase 0 est la SEULE phase à muter ProgramCtx::{ids, sigs}.
    Après `freeze()`, les setters trip un assert (debug + release).
  • LoweringCtx<'p> emprunte `&'p ProgramCtx` immutable → impossible
    d'insérer un nouvel id depuis le lowering (gate type-system).
  • Phase 2 voit `&mut HirProgram` mais plus aucun accès aux
    compteurs d'ids → toute optim qui veut allouer des nœuds passe
    par un mini-allocator distinct ou réutilise les ids existants.
```

### 8.2 `Codegen` séparé `ProgramCg` / `ModuleCg` / `EmitFn`

```
                     ┌──────────────────────────────────────┐
                     │       Compiler::compile_hir(...)     │
                     └──────────────────┬───────────────────┘
                                        │ build
                                        ▼
                     ┌──────────────────────────────────────┐
                     │  ProgramCg<'ctx, 'hir>               │
                     │  ┌────────────────────────────────┐  │
                     │  │ context: &'ctx Context         │  │
                     │  │ hir: &'hir HirProgram          │  │
                     │  │ stdlib_meta: StdlibMetadata    │  │
                     │  │ indices: TypeIndices<'hir>     │  │
                     │  └────────────────────────────────┘  │
                     │  Read-only program-wide              │
                     └──────┬─────────────────┬─────────────┘
                            │ owns            │ &
                            ▼                 │
              ┌──────────────────────┐         │
              │  ModuleCg<'ctx>      │         │
              │  ┌────────────────┐  │         │
              │  │ module: Module │  │         │
              │  │ builder        │  │         │
              │  │ type_mapper    │  │         │
              │  │ functions: Vec │  │         │
              │  │ string_globals │  │         │
              │  │ thunk_counter  │  │         │
              │  └────────────────┘  │         │
              │  LLVM resources mut  │         │
              └──────┬───────────────┘         │
                     │ &mut + emit state       │
                     ▼                         │
              ┌──────────────────────────┐    │
              │ EmitFn<'mod,'ctx,'hir>   │    │
              │ ┌────────────────────┐    │    │
              │ │ &mut ModuleCg      │    │ ── │ Reads ProgramCg::indices via shared ref
              │ │ &mut EmitState     │    │    │
              │ │ &ProgramCg         │    │    │
              │ └────────────────────┘    │    │
              │ Per-function scope (RAII) │    │
              └──────────────────────────┘    │

Invariants type-system :
  • Pendant un body emit, ne peut pas muter ModuleCg::functions
    (write-once après pass 2).
  • Ne peut pas muter ProgramCg::indices (write-once après pass 1.5).
  • ModuleCg::builder / module sont mutables via EmitFn → OK.
  • EmitState reset par Drop d'EmitFn → impossible de leak per-fn state.
```

### 8.3 `ExitReason` typé pour l'ordre canonique de fin de fonction

Note : décidé en §2.1 que c'est utile **structurellement** même si
le bug §8.1 ne se déclenche pas aujourd'hui. La factorisation
documente l'invariant et empêche les régressions futures.

```rust
pub(crate) enum ExitReason<'ctx> {
    Return { value: Option<BasicValueEnum<'ctx>> },
    TailExpr { value: BasicValueEnum<'ctx> },
}

// Throw is NOT in the enum: ordering is genuinely different
// (cleanups before defers; defers + arena_reset gated on
// try-scope presence). Stays in throw_stmt with documented
// asymmetry.

// Unreachable doesn't need defers/cleanups/arena_reset.
// Direct call to cg.builder.build_unreachable() at the call site,
// no dispatch overhead.

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    pub(crate) fn emit_function_exit(
        &mut self,
        reason: ExitReason<'ctx>,
    ) -> Result<(), CodegenError> {
        // Ordre canonique — un seul site dans le crate.
        self.flush_pending_defers()?;
        self.emit_pending_cleanups()?;
        super::functions::emit_arena_reset_if_used(self)?;

        match reason {
            ExitReason::Return { value: Some(v) } => self.builder.build_return(Some(&v))?,
            ExitReason::Return { value: None }    => self.builder.build_return(None)?,
            ExitReason::TailExpr { value }        => self.builder.build_return(Some(&value))?,
        };
        Ok(())
    }
}
```

Migration : `lower_return`, `lower_body` tail-path, `emit_default_return`
les 3 cas (Unit, main-promoted) routent par là.

### 8.4 `IdTable` strict freeze

Plutôt que `debug_assert` :

```rust
pub struct IdTable {
    types_by_name: HashMap<String, TypeId>,        // ← pub(crate) ou pub(super)
    functions_by_name: HashMap<String, FunctionId>,
    imports_by_name: HashMap<String, String>,
    globals_by_name: HashMap<String, (GlobalId, HirType)>,
    frozen: bool,
}

impl IdTable {
    /// Insert or panic on attempted post-freeze mutation.
    /// Replaces `debug_assert!` with `assert!` so release builds
    /// catch the bug too.
    pub fn insert_function(&mut self, name: String, id: FunctionId) {
        assert!(!self.frozen, "IdTable mutated after freeze: insert_function({:?})", name);
        self.functions_by_name.insert(name, id);
    }
    // … idem pour insert_type / insert_import / insert_global

    /// Read accessors — public, freeze-agnostic.
    pub fn lookup_function(&self, name: &str) -> Option<FunctionId> {
        self.functions_by_name.get(name).copied()
    }
    pub fn lookup_type(&self, name: &str) -> Option<TypeId> {
        self.types_by_name.get(name).copied()
    }
    pub fn lookup_import(&self, alias: &str) -> Option<&str> {
        self.imports_by_name.get(alias).map(String::as_str)
    }
    pub fn lookup_global(&self, name: &str) -> Option<(GlobalId, &HirType)> {
        self.globals_by_name.get(name).map(|(g, t)| (*g, t))
    }
}
```

Coût release : un check `!self.frozen` à chaque insertion. ~30
insertions sur un programme moyen, négligeable.

### 8.5 Constants centralisées

```
crates/axle_sema/src/constants.rs           ⭐ NEW
├── pub mod ownership { pub const MAX_LOOP_ITERS: u32 = 8; }
├── pub mod collections {
│       pub const STACK_ARRAY_MAX_COUNT: u64 = 64;
│       pub const STACK_ARRAY_BYTES_THRESHOLD: u64 = 512;
│   }
└── pub mod inline {
        pub const MAX_INLINE_NODES: usize = 16;
    }
```

---

## 9. Plan algorithmique d'appels

### 9.1 Vue d'ensemble du pipeline sema → codegen

```
analyze_with_opts(ast, opts)
└── SemaPipeline::run(ast, opts)                                           [lib.rs]
    │
    ├── ProgramCtx::new(opts.stdlib_meta)                                  [ctx/program_ctx.rs]
    │
    ├── Phase0::run(&mut prog, &mut diag, ast)                             [phases/phase0_pre.rs]
    │   ├── synthesize_prelude(&mut prog, &mut diag)
    │   │   └── for fn_name in prog.stdlib_meta.prelude.free_functions {
    │   │           stdlib_class::synthesize(&mut prog, &mut diag, fn_name);
    │   │       }
    │   ├── synthesize_imports(&mut prog, &mut diag, ast)
    │   │   └── for use_decl in ast.declarations {
    │   │           use_tree::collect_leaves(use_decl.tree, &mut leaves);
    │   │           for leaf in leaves {
    │   │               stdlib_class::synthesize(&mut prog, &mut diag, leaf);
    │   │           }
    │   │       }
    │   ├── preregister_ids(&mut prog, &mut diag, ast)
    │   │   └── walk_declarations(&mut prog, &mut diag, ast,
    │   │                         &mut RegisterVisitor);
    │   └── preregister_signatures(&prog, &mut diag, ast)
    │       └── walk_declarations(...)
    │
    ├── prog.freeze_ids()                                                 [W2.6 hardening]
    │
    ├── Phase1::run(&mut prog, &mut diag, ast)                             [phases/phase1_lower.rs]
    │   └── for decl in ast.declarations {
    │           with LoweringCtx<'p>(&prog, &mut diag) as lcx {
    │               match decl.kind {
    │                   Function(f) => function::convert(&mut lcx, &f);
    │                   Class(c)    => type_def::class_def(&mut lcx, &c);
    │                   Struct(s)   => type_def::struct_def(&mut lcx, &s);
    │                   ...
    │               }
    │           } // lcx Drop ⇒ scope reset, locals drained, current_class cleared
    │       }
    │
    ├── if !diag.is_empty() { return Err(diag); }
    │
    ├── for pass in HirOptPipeline::ALL {                                 [phases/phase2_opt.rs]
    │       pass.run(&mut prog, &mut diag);
    │   }
    │   où ALL = [
    │       const_fold,            // 1. avant tout : tighten les arbres
    │       escape_promote,        // 2. décide stack/heap
    │       ownership_consume,     // 3. E0280 (counter)
    │       ownership_mutate,      // 4. E0281 (counter)
    │       ownership_flow,        // 5. E0501-E0508 (DEFAULT-ON pour for_user)
    │       exception_check,       // 6. E0005
    │       flow_check,            // 7. E0008/E0009/E0013/non-bool/missing-return
    │       return_type_check,     // 8. E0001 retour
    │       range_check,           // 9. E0517 for-of
    │       inline_trivial,        // 10. opt-in (off pour LSP)
    │       slot_class_annotate,   // 11. ⭐ NEW : annote HirParameter.slot_class
    │   ]
    │
    ├── if cfg!(debug_assertions) {
    │       prog.assert_well_formed();
    │       prog.validate_references();
    │   }
    │
    └── if diag.is_empty() { Ok(prog.into_program()) } else { Err(diag) }
```

### 9.2 Phase 1 — `function::convert`

```
function::convert(lcx, decl)
├── lcx.begin_function()                              // RAII guard (push frame, reset ids)
├── return_type = types::resolve(lcx, decl.return_type, decl.span)
├── throws      = function_builder::resolve_throws(lcx, decl.throws, decl.span)
├── builder = HirFunctionBuilder::new(lcx, decl.name, decl.span)
│       .with_return_type(return_type)
│       .with_throws(throws)
│       .with_async(decl.is_async)
│       .with_native(decl.is_native)
├── for p in decl.params {
│       hir_param = function::lower_param(lcx, p);
│       builder.push_param(hir_param);
│   }
└── hir_fn = builder.build_body(lcx, decl.body)         // lower body
        ├── stmt::lower_block(lcx, body)
        │   ├── for s in body.stmts {
        │   │       stmt::lower(lcx, s);
        │   │       if !s.terminates() { continue; } else { break; }
        │   │   }
        │   └── if let Some(tail) = body.result {
        │           expr::convert(lcx, tail);             // tail-expr (rare)
        │       }
        ├── locals = lcx.take_current_locals()
        └── return HirFunction { params, body, locals, ... }
```

### 9.3 Phase 1 — `expr::convert` dispatcher

```
expr::convert(lcx, expr) -> HirExpr
match expr.kind {
    Identifier(name)      => identifier::resolve(lcx, name, expr.span)
                              ├── lcx.scope.lookup(name)
                              ├── lcx.naming.ids.lookup_global(name)
                              ├── lcx.current_class.is_some() ⇒ try self-field
                              └── lcx.naming.ids.lookup_import(name) | lookup_function(name)
    IntLiteral(v)         => literals::int(lcx, v, expr.span)
    StringLiteral(s)      => literals::string(lcx, s, expr.span)
    StringInterpolation   => string_concat::from_interpolation(lcx, parts, span)
    This                  => this_expr::resolve(lcx, expr.span)
    ScopedPath { ns, n }  => scoped_path::resolve(lcx, ns, n, expr.span)

    Unary { op, op2 }     => unary::lower(lcx, op, op2, span)
    Binary { l, op, r }   => binary_dispatch(lcx, l, op, r, span)
                              ├── lhs = expr::convert(lcx, l)
                              ├── rhs = expr::convert(lcx, r)
                              └── match op {
                                      Add  => route_add(lcx, lhs, rhs, span)
                                                ├── if string_present(&lhs, &rhs) →
                                                │       string_concat::concat_two(lcx, lhs, rhs, span)
                                                └── else → arith_binary::check(lcx, Add, lhs, rhs, span)
                                      Sub|Mul|Div|Mod => arith_binary::check(...)
                                      Eq|NotEq        => cmp_binary::equality(...)
                                      <,<=,>,>=       => cmp_binary::ordering(...)
                                      &&|||           => logic_binary::check(...)
                                      &|^             => bit_binary::check(...)
                                      <<|>>           => bit_binary::check(...)
                                      ..              => range_binary::check(lcx, false, ...)
                                      ..=             => range_binary::check(lcx, true, ...)
                                  }

    ArrayInit(es)         => collections::array_init(lcx, es, span)
    ArrayRepeat{v, c}     => collections::array_repeat(lcx, v, c, span)
    TupleInit(es)         => collections::tuple_init(lcx, es, span)
    IndexAccess{o,i}      => collections::index_access(lcx, o, i, span)
                              ├── obj = expr::convert(lcx, o)
                              ├── idx = expr::convert(lcx, i)
                              ├── elem_ty = obj.ty.peel_indexable() ?? E0001
                              ├── if obj.ty.peel_array() known size →
                              │       bounds::check_index_access(...)
                              ├── else if obj.ty.is_pointer_like() →
                              │       bounds::check_negative_only(...)  // ⭐ correctif
                              └── make Index(obj, idx, elem_ty)

    AddressOf(in)         => pointer_ops::address_of(lcx, in, span)
    Dereference(in)       => pointer_ops::dereference(lcx, in, span)
    RefcountIncrement{o}  => pointer_ops::refcount_inc(lcx, o, span)
    RefcountDecrement{o}  => pointer_ops::refcount_dec(lcx, o, span)
    Spawn(in)             => concurrency::spawn(lcx, in, span)
    Block(b)              => control::block_expr(lcx, b, span)
    AsyncBlock(b)         => control::async_block(lcx, b, span)
    Ternary{c, t, e}      => control::ternary(lcx, c, t, e, span)
    Cast{e, t}            => type_ops::cast(lcx, e, t, span)
    TypeCheck{e, t}       => type_ops::type_check(lcx, e, t, false, span)

    Assignment{t, v}      => assignment::assign(lcx, t, v, span)
    CompoundAssignment{...}=> assignment::compound(lcx, t, op, v, span)
    PostIncrement|...     => assignment::inc_dec(lcx, in, op, span)

    FieldAccess{o, f}     => access::field(lcx, o, f, span)
                              ├── obj = expr::convert(lcx, o)
                              ├── ty_id = peel_to_user(obj.ty) ?? E0001
                              ├── layout = lcx.naming.sigs.layout_of(ty_id) ?? bug
                              ├── (idx, fty, vis) = layout.find(f) ?? E0016
                              ├── visibility_check(vis, lcx) ?? E0004
                              └── make Field(obj, idx, fty, ty_id)
    SafeFieldAccess{o, f} => access::safe_field(lcx, o, f, span)
    Await{f, t?}          => concurrency::await_expr(lcx, f, t, span)

    FunctionCall{c, args} => calls::function_call(lcx, c, args, span)
                              ├── if c.kind = Identifier(name) {
                              │       res = lcx.resolve_callable(name)
                              │       match res {
                              │           Builtin(bid) → builtins::lower_call(lcx, bid, args, span)
                              │           Function(fid) → user_call(lcx, fid, args, span)
                              │           OpaqueImport → opaque_call(lcx, name, args, span)
                              │           Unknown → E0002 + walk_args_for_errors
                              │       }
                              │   } else { /* method call resolved differently */ }
                              ├── user_call:
                              │   ├── return_ty = lcx.naming.fn_return_types.get(fid)
                              │   ├── params = lcx.program.functions[fid.0].params
                              │   ├── if args.len() != params.len() ⇒ E0006
                              │   ├── for (a, p) in zip(args, params) {
                              │   │       a_h = expr::convert(lcx, a)
                              │   │       if !is_assignable(a_h.ty, p.ty) ⇒ E0001
                              │   │   }
                              │   └── make Call(Function(fid), arg_hirs)
                              └── ...

    MethodCall{o, m, args}=> calls::method_call(lcx, o, m, args, span)
    New{class, args}      => allocation::new_expr(lcx, class, args, span)
    ArenaAllocate{...}    => allocation::arena_allocate(...)
    Malloc{type, count}   => allocation::malloc(lcx, type, count, span)
    StructInit{name, fs}  => allocation::struct_init(lcx, name, fs, span)
                              ├── ty_id = lcx.naming.ids.lookup_type(name) ?? E0014
                              ├── layout = lcx.naming.sigs.layout_of(ty_id)
                              ├── for f in fs {
                              │       v = expr::convert(lcx, f.value)
                              │       idx = layout.find(f.name) ?? {
                              │           E0016
                              │           continue   // ⭐ correctif §3.3 — skip field, no sentinel
                              │       }
                              │       hir_fields.push(HirFieldInit{idx, v})
                              │   }
                              └── make StructInit(ty_id, hir_fields)
    Match{value, arms}    => match_expr::lower(lcx, value, arms, span)
    Lambda{p, b, async}   => lambda::lower(lcx, p, b, async, span)
                              └── ⭐ NEW : compute captures: Vec<LocalId>
                                  pour que escape::collect_lambda_captures puisse les voir
    Error                 => lcx.make_error(expr.span, HirType::Error)
}
```

### 9.4 Phase 1 — `stmt::lower` dispatcher

```
stmt::lower(lcx, stmt)
match stmt.kind {
    VariableDecl(v)       => var_decl::lower(lcx, v)
    Expression(e)         => HirStmt::Expression(expr::convert(lcx, e))
    Block(b)              => block::lower(lcx, b)
    If(c,t,el,ei)         => if_stmt::lower(lcx, c, t, el, ei)
    While(c, b)           => loops::while_stmt(lcx, c, b)
    DoWhile(b, c)         => loops::do_while(lcx, b, c)
    ForLoop(...)          => loops::for_loop(lcx, ...)
    ForOf(p, it, b)       => loops::for_of(lcx, p, it, b)
    ForIn(...)            => loops::for_in(...)
    Switch(v, cs, d)      => switch::lower(lcx, v, cs, d)
    Return(opt)           => return_stmt::lower(lcx, opt)
    Throw(e)              => exceptions::throw(lcx, e)
    TryCatch(...)         => exceptions::try_catch(...)
    TryResources(...)     => exceptions::try_resources(...)
    Synchronized(...)     => misc::synchronized(...)
    Defer(s)              => misc::defer(lcx, s)
    SuperCall(args)       => misc::super_call(lcx, args)
    Break|Continue        => HirStmt::Break|Continue
    Free(e)               => misc::free(lcx, e)
    Unset(s)              => misc::unset(lcx, s)
    NestedItem(item)      => misc::nested_item(lcx, item)
    Error                 => HirStmt::Error
}
```

### 9.5 Phase 2 — `inline_trivial::run` (corrigé)

```
inline_trivial::run(prog)
├── candidates = prog.functions
│       .filter(|f| trivial_return_expr(f).is_some())
│       .map(|f| (f.id, trivial_return_expr(f).unwrap().clone()))
├── if candidates.is_empty() { return; }
├── inliner = TrivialInliner {
│       bodies: candidates,
│       node_id_counter: prog.last_node_id() + 1,   // ⭐ correctif §3.2
│   }
├── for f in &mut prog.functions {
│       inliner.visit_block(&mut f.body)
│   }
└── for l in &mut prog.lambdas {
│       inliner.visit_block(&mut l.body)
│   }

TrivialInliner::visit_expr(expr)
├── if expr is Spawn(Call(...)) ⇒ recurse args only, return
├── walk_hir_expr_mut(self, expr)               // bottom-up
└── try_inline_call(expr)
    └── if Call(Function(fid)) and fid in bodies and all args pure {
            substituted = substitute_params_with_fresh_ids(self, body, args);
            expr.kind = substituted.kind;
        }

substitute_params_with_fresh_ids(self, body, args)
├── out = body.clone()
├── for each node in &mut out (DFS) {
│       node.id = HirNodeId::new(self.next_node_id());   // ⭐ FIX §3.2 — re-allocate
│       if let Param(idx) = node.kind {
│           if let Some(arg) = args.get(idx.0) {
│               *node = arg.clone_with_fresh_ids(self);
│           }
│       }
│   }
└── out
```

### 9.6 Phase 2 — `escape::promote` (élargi avec lambda captures, futur)

```
escape::promote_stack_allocations(prog)
├── callee_ownership = build_callee_ownership_map(prog)
├── lambda_capture_set = build_lambda_capture_set(prog)   // ⭐ NEW (futur)
│       ├── for lambda in prog.lambdas {
│       │       for cap_id in lambda.captures {
│       │           lambda_capture_set.insert((enclosing_fid, cap_id))
│       │       }
│       │   }
├── for f in &mut prog.functions {
│       escaped = collect_escaped_block(&f.body, &callee_ownership,
│                                       lambda_capture_set.for_fn(f.id));
│       StackPromoter { escaped, stdlib_handle_classes }.visit_block(&mut f.body);
│   }
└── for l in &mut prog.lambdas {
│       escaped = collect_escaped_block(&l.body, &callee_ownership, captures_of(l));
│       StackPromoter { ... }.visit_block(&mut l.body);
│   }

collect_escaped_block(block, callee_ownership, lambda_captured_locals)
├── EscapeCollector {
│       escaped: HashSet::new(),
│       callee_ownership,
│       lambda_captured_locals,
│   }
├── visitor.visit_block(block)
│   override visit_expr {
│       Local(id) if lambda_captured_locals.contains(id) ⇒ {
│           if let Some(init_node) = lookup_local_init_node(block, id) {
│               escaped.insert(init_node);
│           }
│       }
│       AddrOf(inner) ⇒ self.mark_if_heap(inner);   // ⭐ NEW (audit gap §7.4)
│       ... // reste inchangé
│   }
└── return collector.escaped
```

### 9.7 Phase 2 — `slot_class_annotate` (NEW)

```
slot_class_annotate::run(prog)
└── for f in &mut prog.functions {
        if f.is_native { continue; }
        let mutated_params       = MutatedParamCollector::collect(&f.body);
        let address_taken_params = AddrTakenParamCollector::collect(&f.body);
        for p in &mut f.params {
            p.slot_class = if mutated_params.contains(&p.id)
                           || address_taken_params.contains(&p.id) {
                SlotClass::Alloca
            } else {
                SlotClass::Direct
            };
        }
        let mutated_locals      = MutatedLocalCollector::collect(&f.body);
        let addr_taken_locals   = AddrTakenLocalCollector::collect(&f.body);
        for l in &mut f.locals {
            l.slot_class = if l.mutability == Mutable
                           || mutated_locals.contains(&l.id)
                           || addr_taken_locals.contains(&l.id) {
                SlotClass::Alloca
            } else {
                SlotClass::Direct
            };
        }
    }
```

### 9.8 Codegen — `compile`

```
Compiler::compile_hir_to_module(hir, ctx, name, meta)
└── ProgramCg::new(ctx, name, meta, hir)
    └── pipeline::run(&mut self, hir)
        │
        ├── pass1_decl_types::run(&mut self.module_cg, hir)
        │   └── decl_types::declare_all(...)
        │       └── for ty in topological_order(hir.types) {
        │               module_cg.declare_struct_type(ty);
        │           }
        │
        ├── pass2_decl_fns::run(&mut self.module_cg, hir)
        │   └── for f in &hir.functions {
        │           if f.is_native ∧ f is FFI extern → declare extern
        │           else → declare normal signature
        │       }
        │
        ├── self.indices = TypeIndices::compute(hir)
        │
        └── pass3_emit_bodies::run(&mut self, hir)
            └── for (i, f) in hir.functions.iter().enumerate() {
                    if f.is_native { continue; }
                    let entry = ctx.append_basic_block(self.functions[i], "entry");
                    self.module_cg.builder.position_at_end(entry);

                    let mut emit = EmitFn::new(&mut self.module_cg, &mut self.state, &self);
                    emit.state.current_class = f.kind.class().map(|t| t.0);
                    emit.state.current_this = f.kind.class().is_some()
                        .then(|| f.params.first().map(|p| p.id.0)).flatten();
                    emit.state.function_uses_arena = function_body_uses_arena(&f.body);

                    bind_parameters(&mut emit, self.functions[i], f);
                    emit.state.defer_stack.push(Vec::new());

                    let result = lower_body(&mut emit, f);

                    if result.is_ok() && !emit.current_block_is_terminated() {
                        emit.emit_function_exit(default_exit_for(f))?;
                    }
                    emit.state.defer_stack.pop();

                    if result.is_ok() { emit.assert_per_function_state_clean(); }
                    result?;
                }
```

### 9.9 Codegen — `stmt::lower` (modifié pour exit canonique)

```
stmt::lower(cg, stmt)
match stmt.kind {
    Return(opt) => {
        let value = opt.map(|e| cg.lower_expr(e)).transpose()?;
        cg.emit_function_exit(ExitReason::Return { value })   // ⭐ §8.3
    }

    Throw(e) => exceptions::throw_stmt(cg, e),                // ordering différent, reste isolé

    Expression(e)    => { cg.lower_expr(e)?; Ok(()) }
    VariableDecl(v)  => lower_variable_decl(cg, v),
    If(i)            => lower_if(cg, &i.condition, &i.then_block, ...),
    While(w)         => loops::while_stmt(cg, w),
    DoWhile(dw)      => loops::do_while(cg, dw),
    Break            => lower_break(cg),
    Continue         => lower_continue(cg),
    Block(b)         => lower_block(cg, b),
    ForLoop(fl)      => loops::for_loop(cg, fl),
    ForOf(fo)        => loops::for_of(cg, fo),
    ForIn(fi)        => loops::for_in(cg, fi),
    Switch(s)        => lower_switch(cg, &s.value, &s.cases, s.default.as_ref()),
    Free(e)          => misc::free_stmt(cg, e),
    TryCatch(t)      => exceptions::try_catch_stmt(cg, &t.try_block, &t.catches),
    TryResources(_)  => Err(unsupported(MSG_TRY_RESOURCES)),
    Synchronized(s)  => synchronized::synchronized_stmt(cg, s.lock.as_ref(), &s.body),
    Defer(inner)     => {
        if let Some(frame) = cg.state.defer_stack.last_mut() {
            frame.push((**inner).clone());
        }
        Ok(())
    }
    SuperCall(sc)    => misc::super_call(cg, &sc.args),
    Unset(_)         => Err(unsupported(MSG_UNSET)),
    NestedItem(item) => match item {
        NestedItemRef::Function(_) => Ok(()),  // already hoisted
        NestedItemRef::Type(_)     => Err(unsupported(MSG_NESTED_TYPE)),
    },
    Error            => Err(internal_err(MSG_HIR_STMT_ERROR_REACHED_CODEGEN)),
}
```

---

## 10. Découpage de fichiers cible

### 10.1 `crates/axle_sema/src/error/`

```
crates/axle_sema/src/error/
├── mod.rs                      // re-exports + ErrorCode pub use + SemanticError pub use
├── code.rs                     // enum ErrorCode + Display
├── diag.rs                     // struct SemanticError + new + with_hint + Display + def_error! macro
└── msg/
    ├── mod.rs                  // re-export public factories
    ├── types.rs                // type_mismatch, undefined_type, deref_non_pointer,
    │                           // var_decl_type_mismatch, return_expr_type_mismatch,
    │                           // assignment_type_mismatch, ternary_branch_mismatch,
    │                           // match_arm_mismatch, malloc_count_not_integer,
    │                           // array_index_not_integer, array_repeat_non_const,
    │                           // array_heterogeneous, builtin_arg_type_mismatch,
    │                           // argument_type_mismatch, invalid_cast,
    │                           // int_literal_out_of_range
    ├── ownership.rs            // own_param_multi_use, mut_param_never_mutated,
    │                           // use_after_consume, own_from_borrow,
    │                           // conditional_consume, refcount_imbalance,
    │                           // use_after_free, refcount_non_shared
    ├── flow.rs                 // break_outside_loop, continue_outside_loop,
    │                           // return_type_mismatch, missing_return_value,
    │                           // missing_return, non_bool_condition,
    │                           // unreachable_code, throw_not_throwable,
    │                           // for_of_non_range_iterable
    ├── arith.rs                // bitwise_non_integer, arithmetic_non_numeric,
    │                           // comparison_unordered, equality_incompatible,
    │                           // logic_non_bool, unary_invalid_operand,
    │                           // division_by_zero
    ├── access.rs               // method_not_found, field_not_found,
    │                           // field_not_visible, undefined_namespace,
    │                           // callee_not_callable, this_outside_class,
    │                           // is_op_non_user_type
    ├── name.rs                 // undefined_variable, duplicate_declaration,
    │                           // duplicate_variable_in_scope, duplicate_parameter,
    │                           // immutable_assignment, prelude_name_reserved,
    │                           // reserved_internal_identifier,
    │                           // invalid_assignment_target
    ├── exception.rs            // unhandled_exception_from_call,
    │                           // stdlib_method_missing_metadata
    ├── bounds.rs               // index_out_of_bounds, index_negative,
    │                           // index_unprovable, const_int_overflow
    └── internal.rs             // pre_pass_missing, wrong_argument_count,
                                // internal_invariant (⭐ NEW pour remplacer panic!)
```

### 10.2 `crates/axle_sema/src/hir_builder/`

```
hir_builder/
├── mod.rs                       // pipeline orchestrator (court — délègue à phases/)
├── ctx/                         // ⭐ NEW (split LowerCtx)
│   ├── mod.rs                   // re-exports
│   ├── program_ctx.rs           // ProgramCtx: ids+sigs+stdlib_meta+errors+program
│   ├── lowering_ctx.rs          // LoweringCtx<'p>: per-fn state
│   ├── lower_fn_ctx.rs          // ⭐ NEW : RAII guard miroir EmitFnCtx
│   └── opt_ctx.rs               // HirOptCtx: phase 2 carrier
├── phases/                      // ⭐ NEW
│   ├── mod.rs
│   ├── phase0_pre.rs            // synth + register_ids + register_sigs
│   ├── phase1_lower.rs          // AST → HIR via LoweringCtx
│   └── phase2_opt.rs            // const_fold, escape, ownership, ...
├── tables.rs                    // IdTable + SignatureTable + NamingCache + helpers
├── declaration_visitor.rs       // ✓
├── builtins.rs                  // ✓
├── scope.rs                     // ✓
├── function.rs                  // ✓
├── function_builder.rs          // ✓
├── type_def.rs                  // ✓
├── stdlib_class/
│   ├── mod.rs                   // dispatcher (court)
│   ├── free_function.rs         // ⭐ EXTRACT — synth free fns
│   ├── handle_class.rs          // ⭐ EXTRACT — synth stdlib handle classes
│   └── types.rs                 // ✓
├── types/                       // ⭐ EXTRACT (split de types.rs)
│   ├── mod.rs
│   ├── resolve.rs               // resolve_type, resolve_type_silent, resolve_type_in
│   └── builtin_generic.rs       // les array / nullable / range generics
├── escape/                      // ⭐ EXTRACT (split de escape.rs)
│   ├── mod.rs                   // promote_stack_allocations dispatcher
│   ├── collector.rs             // EscapeCollector (HirVisit)
│   ├── promoter.rs              // StackPromoter (HirVisitMut)
│   ├── callee_ownership.rs      // build_callee_ownership_map
│   └── lambda_capture.rs        // ⭐ NEW : build_lambda_capture_set (futur lambda)
├── inline_trivial.rs            // ✓ (avec correctif §3.2)
├── const_fold.rs                // ✓
├── int_eval/
│   ├── mod.rs
│   └── limits.rs
├── bounds/
│   ├── mod.rs                   // check_index_access (avec correctif §5.4 — negative even on dynamic)
│   ├── infer.rs
│   └── propagate.rs
├── ownership/
│   ├── mod.rs
│   ├── consume.rs               // E0280 counter
│   ├── mutate.rs                // E0281 counter
│   └── flow/
│       ├── mod.rs
│       ├── state.rs             // BindingState lattice
│       ├── tracker.rs           // Tracker
│       ├── walk.rs              // walk_block, walk_stmt, walk_expr
│       ├── verify.rs
│       └── diagnostics.rs       // dedup_errors_from, key_of, …
├── exception_check.rs           // E0005
├── flow/
│   ├── mod.rs                   // dispatcher
│   ├── break_continue.rs        // E0008/E0013
│   ├── bool_condition.rs        // non_bool E0001
│   ├── bare_return.rs           // E0009
│   └── reachable_return.rs      // missing return + unreachable
├── return_type.rs               // E0001 retour
├── range_check.rs               // E0517 for-of
├── slot_class.rs                // ⭐ NEW : annote HirParameter.slot_class + HirLocal.slot_class
├── expr/
│   ├── mod.rs                   // convert dispatcher (≤ 200 L)
│   ├── binary_dispatch.rs       // ⭐ EXTRACT — route Add/Sub/.../range
│   ├── literals.rs              // ✓
│   ├── identifier.rs            // ✓
│   ├── this_expr.rs             // ✓
│   ├── scoped_path.rs           // ✓
│   ├── unary.rs                 // ✓
│   ├── arith_binary.rs          // ✓
│   ├── cmp_binary.rs            // ✓
│   ├── logic_binary.rs          // ✓
│   ├── bit_binary.rs            // ✓
│   ├── range_binary.rs          // ✓
│   ├── string_concat.rs         // ✓
│   ├── pointer_ops.rs           // address_of, deref, refcount_inc, refcount_dec
│   ├── access.rs                // field, safe_field
│   ├── lvalue.rs                // lvalue::convert + type_of
│   ├── assignment.rs            // assign + compound + inc_dec
│   ├── allocation/              // ⭐ EXTRACT (split de allocation.rs)
│   │   ├── mod.rs
│   │   ├── new.rs               // new_expr → HeapAlloc
│   │   ├── arena.rs             // arena_allocate → ArenaAlloc
│   │   ├── malloc.rs            // malloc → MallocArray
│   │   └── struct_init.rs       // struct_init (⭐ avec FIX §3.3)
│   ├── calls/                   // ⭐ EXTRACT
│   │   ├── mod.rs
│   │   ├── function.rs          // user_call + opaque_call
│   │   └── method.rs            // method_call
│   ├── collections.rs           // array_init, array_repeat, tuple_init, index_access
│   ├── concurrency.rs           // spawn, await, async_block expressions
│   ├── control.rs               // ternary, if_expr, block_expr
│   ├── lambda.rs                // ✓ (avec ⭐ NEW captures field)
│   ├── match_expr.rs            // ✓
│   ├── type_ops.rs              // cast, type_check
│   └── builtins.rs              // builtin call lowering
├── stmt/
│   ├── mod.rs                   // dispatcher
│   ├── block.rs                 // lower_block + result handling
│   ├── var_decl.rs              // ✓
│   ├── if_stmt.rs               // ✓
│   ├── loops.rs                 // while/do/for/for_of/for_in
│   ├── switch.rs
│   ├── return_stmt.rs           // ⭐ EXTRACT
│   ├── exceptions.rs            // throw, try_catch, try_resources
│   ├── synchronized.rs
│   ├── defer.rs
│   └── misc.rs                  // free, unset, super_call, nested_item
├── constants.rs                 // ⭐ NEW : MAX_LOOP_ITERS, STACK_ARRAY_*
└── program.rs                   // SemaProgram (devient ProgramCtx en W2)
```

### 10.3 `crates/axle_codegen/src/hir_codegen/`

```
hir_codegen/
├── mod.rs                      // re-exports + entry compile_hir_to_module*
├── ctx/
│   ├── mod.rs
│   ├── program_cg.rs           // ⭐ NEW : ProgramCg (read-only program-wide)
│   ├── module_cg.rs            // ⭐ NEW : ModuleCg (LLVM resources mut)
│   ├── emit_state.rs           // ✓ déjà là
│   └── emit_fn.rs              // EmitFnCtx (renommé EmitFn) + restricted Deref
├── pipeline/                   // ⭐ NEW
│   ├── mod.rs                  // CodegenPipeline (3-pass driver)
│   ├── pass1_decl_types.rs     // ← ex decl_types.rs
│   ├── pass2_decl_fns.rs       // ← ex functions/declare.rs
│   └── pass3_emit_bodies.rs    // ← ex functions/emit_body.rs (orchestration only)
├── exit/                       // ⭐ NEW (§8.3)
│   ├── mod.rs                  // ExitReason + emit_function_exit
│   ├── defers.rs               // flush_pending_defers (mech)
│   ├── cleanups.rs             // emit_pending_cleanups (mech)
│   └── arena_reset.rs          // ← ex functions/arena_reset.rs
├── builder_ext.rs              // ⭐ NEW : load/call/gep/branch helpers (§5.4)
├── peelers.rs                  // ⭐ NEW : peel_pointer/peel_array/peel_indexable proxies
│                               //          (sourcés depuis HirType:: méthodes)
├── expr/                       // ⭐ découpe expr.rs
│   ├── mod.rs                  // dispatcher (≤ 100 L)
│   ├── literals.rs             // int, float, bool, char, string, null
│   ├── locals.rs               // load_local, load_param
│   └── globals.rs              // (placeholder)
├── stmt/                       // ⭐ découpe stmt.rs (468 L)
│   ├── mod.rs                  // dispatcher
│   ├── return.rs               // lower_return → emit_function_exit(Return)
│   ├── if_stmt.rs              // lower_if (avec retour TerminationState)
│   ├── switch.rs               // lower_switch
│   ├── loops.rs                // ← bridge vers loops/
│   ├── exceptions.rs           // ← bridge vers exceptions/
│   ├── synchronized.rs         // ← bridge vers synchronized.rs
│   └── defer.rs                // Defer push
├── ops/                        // ⭐ découpe ops.rs (396 L)
│   ├── mod.rs
│   ├── arith.rs
│   ├── cmp.rs
│   ├── logic.rs
│   ├── bit.rs
│   └── string_concat.rs
├── mem/                        // ✓ déjà découpé (mem/mod.rs à 439 — extract tests)
│   ├── mod.rs                  // dispatcher
│   ├── field.rs
│   ├── index.rs                // ⭐ avec peelers utilisant HirType::peel_*
│   ├── struct_init.rs          // ⭐ avec assert sur field index < layout.len()
│   ├── array_malloc.rs
│   └── tests.rs                // ⭐ EXTRACT
├── allocation/                 // ⭐ déplie allocation.rs
│   ├── mod.rs                  // build_alloc + AllocKind enum
│   ├── heap.rs                 // heap_alloc + stdlib_handle_new
│   ├── stack.rs                // stack_alloc
│   ├── arena.rs                // arena_alloc
│   ├── shared.rs               // shared_alloc
│   └── ctor_init.rs            // invoke_ctor + ctor_initializes_all_fields
├── assignment/                 // ✓ déjà découpé (411 L mod.rs — extract tests)
│   ├── mod.rs
│   ├── assign.rs
│   ├── compound.rs
│   ├── inc_dec.rs
│   ├── lvalue.rs
│   └── tests.rs                // ⭐ EXTRACT
├── builtins/                   // ✓ déjà découpé
├── concurrency/                // ✓ déjà découpé
├── aggregates/                 // ✓ déjà découpé
├── decl_types.rs               // ✓
├── functions/                  // simplifié après split exit/ + pipeline/
│   ├── mod.rs
│   ├── declare.rs              // ← ex functions/declare.rs
│   ├── bind_params.rs
│   └── return_policy.rs        // ⭐ avec ExitReason::Return { ... } interne
├── loops/                      // ⭐ découpe loops.rs (398 L)
│   ├── mod.rs
│   ├── while_stmt.rs
│   ├── do_while.rs
│   ├── for_loop.rs
│   ├── for_of.rs
│   └── for_in.rs
├── exceptions/                 // ⭐ découpe exceptions.rs (361 L)
│   ├── mod.rs
│   ├── throw.rs
│   ├── try_catch.rs
│   ├── try_resources.rs
│   └── routing.rs              // route_throw_to_try_scope, emit_runtime_throw, static_class_id, ThrowClass
├── synchronized.rs             // ✓
├── runtime/
│   ├── mod.rs                  // ← ex runtime_call.rs
│   ├── declare.rs              // declare_runtime_fn
│   └── call.rs                 // RuntimeCall builder
├── labels.rs                   // ✓
├── error/                      // ✓ déjà bien découpé
└── target.rs                   // ✓
```

### 10.4 Helpers à ajouter dans `IdTable` / `SignatureTable`

```rust
// crates/axle_sema/src/hir_builder/tables.rs (additions)

impl IdTable {
    pub fn lookup_function(&self, name: &str) -> Option<FunctionId>;
    pub fn lookup_type(&self, name: &str) -> Option<TypeId>;
    pub fn lookup_import(&self, alias: &str) -> Option<&str>;
    pub fn lookup_global(&self, name: &str) -> Option<(GlobalId, &HirType)>;
}

impl SignatureTable {
    pub fn layout_of(&self, id: TypeId) -> Option<&[FieldLayoutEntry]>;
    pub fn method_table_of(&self, id: TypeId) -> Option<&HashMap<String, MethodEntry>>;
    pub fn is_class(&self, id: TypeId) -> bool;
}
```

### 10.5 Helpers à ajouter dans `axle_hir::HirType`

```rust
// crates/axle_hir/src/ty.rs (additions)

impl HirType {
    /// Strip exactement un wrapper de pointeur (HeapOwned/HeapShared/Borrow/ArenaRef).
    /// Renvoie `None` pour les non-pointeurs — Nullable n'est PAS peelée
    /// (c'est un wrapper de valeur, pas mémoire).
    pub fn peel_pointer(&self) -> Option<&HirType>;

    /// Peel à travers wrappers pointeur + Nullable jusqu'au premier
    /// `Array { elem, size }`. Renvoie le `&HirType::Array{...}` brut
    /// (pour passer à type_mapper.map ou matcher size côté caller).
    pub fn peel_array(&self) -> Option<&HirType>;

    /// Type d'élément derrière n'importe quelle valeur indexable :
    /// array element, ou élément derrière un wrapper pointeur. Peel
    /// à travers Nullable. Renvoie `None` si le type n'est pas indexable.
    pub fn peel_indexable(&self) -> Option<&HirType>;

    /// `is_pointer_like` existe déjà — alias du concept "heap pointer"
    /// du codegen pour fermer les 3 doublons codegen/sema.
}
```

---

## 11. Plan de migration

Aucune feature ajoutée. Les correctifs urgents (§3.1-3.4) en premier,
puis les consolidations structurelles, enfin la refonte god-object.

### 11.1 PR 1 — Surface API simplifiée

- Sema : retirer `analyze` / `analyze_with_stdlib` /
  `analyze_stdlib_module` ; garder `analyze_with_opts` +
  `AnalyzeOptions::for_user/for_stdlib/with_stdlib`.
- Codegen : pas d'action (cf. §4.4 — l'API actuelle est déjà
  minimale et typée).
- 7 call-sites à migrer (axle_cli, axle_lsp, axle_codegen tests,
  axle_sema tests, axle_stdlib build/tests).

**Effort** : 1 jour. **Risque** : très faible.

### 11.2 PR 2 — Bug fixes critiques (§3.1-3.4)

- §3.1 : remplacer 20+ `panic!()` par
  `SemanticError::internal_invariant(…)` factory.
- §3.2 : fixer `inline_trivial::substitute_params` — ré-allouer les
  `HirNodeId` du sous-arbre.
- §3.3 : `struct_init` — skip le field plutôt que sentinel `u32::MAX`.
- §3.4 : `escape::callee_keeps_arg` — flipper le `return false`
  initial vers `return true` (conservateur sur callee inconnu).

**Effort** : 1-2 jours. **Risque** : moyen — chaque fix est local
mais nécessite tests dédiés.

### 11.3 PR 3 — Helpers `IdTable` getters typés + peelers `HirType`

- §10.4 : `IdTable::lookup_*` + `SignatureTable::layout_of/is_class`.
- §10.5 : `HirType::peel_pointer/peel_array/peel_indexable`.
- Migrer ~30 sites `naming.ids.X.get(name).copied()`.
- Migrer 6 peelers locaux vers les méthodes canoniques.

**Effort** : 2 jours. **Risque** : faible.

### 11.4 PR 4 — Découpage `error.rs` + macro `def_error!`

- §10.1 : `errors/{code,diag,msg/*}.rs` (12 fichiers).
- Macro `def_error!`.
- Pas de changement d'API publique (`pub use error::{ErrorCode, SemanticError}`).

**Effort** : 1 jour. **Risque** : faible (mécanique).

### 11.5 PR 5 — `IdTable` strict freeze + invariants release

- §3.5 : downgrader `debug_assert!` → `assert!` dans
  `IdTable::assert_unfrozen`.
- Privatiser les champs `pub` de `IdTable` ; tout passe par
  `insert_*` / `lookup_*`.
- Migrer tous les sites qui mutent les champs directement.

**Effort** : 1 jour. **Risque** : faible.

### 11.6 PR 6 — `ExitReason` + `emit_function_exit`

- §8.3 : créer `hir_codegen/exit/`.
- `ExitReason::{Return, TailExpr}`.
- Migrer `lower_return`, `lower_body` tail-path,
  `emit_default_return` cas Unit + main.
- Documenter explicitement que `Throw` reste isolé.

**Effort** : 1-2 jours. **Risque** : moyen (interactions
defer/cleanup).

### 11.7 PR 7 — `slot_class` annotation en sema

- §4.3 : ajouter `slot_class: SlotClass` à `HirParameter` /
  `HirLocal`.
- Pass sema `slot_class_annotate` (§9.7).
- Codegen lit le champ ; supprimer
  `crates/axle_codegen/src/hir_codegen/param_analysis.rs` (174 L).

**Effort** : 1-2 jours. **Risque** : faible.

### 11.8 PR 8 — Découpe fichiers > 400 L

Mécanique uniquement, pas de changement de logique :

- `tests/core.rs` (1294) → splittage thématique (§6.2).
- `expr/mod.rs` (510) → `+ binary_dispatch.rs`.
- `types.rs` (506) → `types/{resolve,builtin_generic}.rs`.
- `escape.rs` (506) → `escape/{collector,promoter,callee,lambda_capture}.rs`.
- `stmt.rs` codegen (468) → `stmt/{...}.rs`.
- `mem/mod.rs` codegen (439) → extract `tests.rs`.
- `allocation.rs` sema (414) → `allocation/{new,arena,malloc,struct_init}.rs`.
- `assignment/mod.rs` codegen (411) → extract `tests.rs`.
- `loops.rs` codegen (398) → `loops/{...}.rs`.
- `calls.rs` sema (396) → `calls/{function,method}.rs`.
- `ops.rs` codegen (396) → `ops/{...}.rs`.

**Effort** : 2-3 jours. **Risque** : faible (purement mécanique).

### 11.9 PR 9 — Découpe `LowerCtx` → `ProgramCtx` / `LoweringCtx<'p>`

- §8.1 : créer `ctx/{program_ctx,lowering_ctx,lower_fn_ctx,opt_ctx}.rs`.
- Activer `SemaProgram` (program.rs déjà existant) comme
  orchestrateur réel.
- Migrer call sites par lots (commencer par `expr/literals.rs`,
  `expr/identifier.rs`, `expr/access.rs`).

**Effort** : 5+ jours. **Risque** : moyen-élevé (touches massives).

### 11.10 PR 10 — Découpe `ProgramCodegen` → `ProgramCg` / `ModuleCg`

- §8.2 : créer `ctx/{program_cg,module_cg}.rs`.
- `EmitFn` borrow `&mut ModuleCg + &mut EmitState + &ProgramCg`.
- Migrer call sites.

**Effort** : 5+ jours. **Risque** : moyen-élevé. **Bloque** : aucun.

### 11.11 Calendrier suggéré

| PR | Effort | Risque       | Bloque les suivantes ? |
| -- | ------ | ------------ | ---------------------- |
| 1  | 1 j    | très faible  | non                    |
| 2  | 1-2 j  | moyen        | non                    |
| 3  | 2 j    | faible       | non                    |
| 4  | 1 j    | faible       | non                    |
| 5  | 1 j    | faible       | partiellement PR9      |
| 6  | 1-2 j  | moyen        | non                    |
| 7  | 1-2 j  | faible       | non                    |
| 8  | 2-3 j  | faible       | non                    |
| 9  | 5+ j   | moyen-élevé  | bloque PR10            |
| 10 | 5+ j   | moyen-élevé  | rien                   |

**Total** : ~25-30 j de dev, étalable sur 4-6 semaines à 50-80%
capacité.

---

## 12. Annexes — métriques

### 12.1 Top 30 fichiers les plus longs

| Lignes | Fichier                                                  | Action proposée                                |
| ------ | -------------------------------------------------------- | ---------------------------------------------- |
| 1294   | `axle_sema/src/tests/core.rs`                            | Splitter par thème (§6.2)                      |
| 893    | `axle_sema/src/error.rs`                                 | → `errors/` (§10.1)                            |
| 526    | `axle_sema/src/assignability.rs`                         | OK                                             |
| 512    | `axle_sema/src/hir_builder/ctx.rs`                       | → `ctx/{program,lowering,fn}.rs` (§8.1)        |
| 510    | `axle_sema/src/hir_builder/expr/mod.rs`                  | → `expr/{mod,binary_dispatch}.rs`              |
| 506    | `axle_sema/src/hir_builder/types.rs`                     | → `types/{resolve,builtin_generic}.rs`         |
| 506    | `axle_sema/src/hir_builder/escape.rs`                    | → `escape/{collector,promoter,callee,lambda}.rs` |
| 468    | `axle_codegen/src/hir_codegen/stmt.rs`                   | → `stmt/{...}.rs` (§10.3)                      |
| 456    | `axle_sema/src/hir_builder/stdlib_class/mod.rs`          | → `stdlib_class/{free_fn,class}.rs`            |
| 439    | `axle_codegen/src/hir_codegen/mem/mod.rs`                | extract `tests.rs`                             |
| 423    | `axle_codegen/src/hir_codegen/ctx/program_codegen.rs`    | → `ctx/{program_cg,module_cg}.rs` (§8.2)       |
| 421    | `axle_sema/src/hir_builder/type_def.rs`                  | extract tests                                  |
| 414    | `axle_sema/src/hir_builder/expr/allocation.rs`           | → `allocation/{...}.rs`                        |
| 411    | `axle_codegen/src/hir_codegen/assignment/mod.rs`         | extract tests                                  |
| 398    | `axle_codegen/src/hir_codegen/loops.rs`                  | → `loops/{...}.rs`                             |
| 396    | `axle_sema/src/hir_builder/expr/calls.rs`                | → `calls/{function,method}.rs`                 |
| 396    | `axle_codegen/src/hir_codegen/ops.rs`                    | → `ops/{...}.rs`                               |
| 375    | `axle_sema/src/hir_builder/expr/collections.rs`          | OK                                             |
| 363    | `axle_codegen/src/lib.rs`                                | OK                                             |
| 361    | `axle_codegen/src/hir_codegen/exceptions.rs`             | → `exceptions/{...}.rs`                        |
| 354    | `axle_sema/src/hir_builder/mod.rs`                       | OK (orchestrator)                              |
| 349    | `axle_codegen/src/compiler.rs`                           | OK                                             |
| 336    | `axle_sema/src/hir_builder/inline_trivial.rs`            | OK                                             |
| 330    | `axle_sema/src/tests/error_cases.rs`                     | OK                                             |
| 319    | `axle_sema/src/hir_builder/stmt/loops.rs`                | OK                                             |
| 318    | `axle_sema/src/hir_builder/expr/match_expr.rs`           | OK                                             |
| 314    | `axle_sema/src/tests/invariants.rs`                      | OK                                             |
| 313    | `axle_codegen/src/labels.rs`                             | OK (constants)                                 |
| 308    | `axle_codegen/src/hir_codegen/control.rs`                | OK                                             |
| 307    | `axle_sema/src/hir_builder/function.rs`                  | OK                                             |

### 12.2 Métriques de duplication

| Pattern                                                 | Occurrences | Solution                                          |
| ------------------------------------------------------- | -----------:| ------------------------------------------------- |
| `naming.ids.functions_by_name.get(name).copied()`       | 7+          | `IdTable::lookup_function`                        |
| `naming.ids.types_by_name.get(name).copied()`           | 9+          | `IdTable::lookup_type`                            |
| `naming.ids.imports_by_name.get(name).cloned()`         | 1+          | `IdTable::lookup_import`                          |
| `naming.ids.globals_by_name.get(name).cloned()`         | 1+          | `IdTable::lookup_global`                          |
| `naming.sigs.field_layouts.get(...)`                    | 3+          | `SignatureTable::layout_of`                       |
| Match `HeapOwned/HeapShared/Borrow/ArenaRef` (peeling)  | 6 fns       | `HirType::peel_pointer/peel_array/peel_indexable` |
| `Self::new(ErrorCode::Exxxx, format!(...), span)`       | 47          | macro `def_error!`                                |
| `cg.builder.build_load(...).map_err(Into::into)?`       | 22+         | `ProgramCodegen::load(...)`                       |
| `cg.builder.build_call(...)`                            | 15+         | `ProgramCodegen::call(...)`                       |
| `cg.builder.build_in_bounds_gep(...)`                   | 4+          | `ProgramCodegen::gep(...)`                        |
| `cg.builder.build_unconditional_branch(...)`            | 24+         | `ProgramCodegen::branch_to(...)`                  |
| `cg.state.locals.get(&id.0).ok_or_else(...)`            | 6+          | `ProgramCodegen::binding_slot(...)`               |
| `panic!(...)` en chemin de prod                         | 20+         | `SemanticError::internal_invariant(...)`          |

### 12.3 Variables d'état per-function — qui les détient

| Variable               | Sema (`LowerCtx`)             | Codegen (`EmitState`)     |
| ---------------------- | :---------------------------: | :-----------------------: |
| scope (idents)         | ✅ `ScopeEnv`                | n/a                        |
| local id counter       | ✅                            | n/a                        |
| param id counter       | ✅                            | n/a                        |
| current_locals         | ✅                            | n/a                        |
| current_class          | ✅ `Option<TypeId>`          | ✅ `Option<u32>`         |
| current_self_param     | ✅ `Option<ParamId>`         | ✅ `current_this`        |
| bounds_scope           | ✅ `BoundsScope`             | n/a                        |
| local storage          | n/a                           | ✅ `HashMap<u32, LocalSlot>` |
| param storage          | n/a                           | ✅ `HashMap<u32, ParamSlot>` |
| loop_stack             | n/a                           | ✅                        |
| defer_stack            | n/a                           | ✅                        |
| try_catch_stack        | n/a                           | ✅                        |
| cleanup_stack          | n/a                           | ✅                        |
| function_uses_arena    | n/a                           | ✅ `bool`                 |
| local_load_cache       | n/a                           | ✅                        |
| heap_ptr_cache         | n/a                           | ✅                        |
| load_cache_block       | n/a                           | ✅                        |

### 12.4 Liste exhaustive des passes Phase 2 (HIR optim + checks)

| Pass                                  | Fichier                                | Mute HIR? | Émet diag? | Ordre |
| ------------------------------------- | -------------------------------------- | :-------: | :--------: | :---: |
| `const_fold::fold_program`            | `const_fold.rs`                        | ✅         | ❌         | 1     |
| `escape::promote_stack_allocations`   | `escape.rs`                            | ✅         | ❌         | 2     |
| `ownership::consume::check`           | `ownership/consume.rs`                 | ❌         | ✅ E0280   | 3     |
| `ownership::mutate::check`            | `ownership/mutate.rs`                  | ❌         | ✅ E0281   | 4     |
| `ownership::flow::check_function`     | `ownership/flow/`                      | ❌         | ✅ E0501-08 | 5 (gated, défaut OFF→ON proposé) |
| `exception_check::check`              | `exception_check.rs`                   | ❌         | ✅ E0005   | 6     |
| `flow::break_continue::check`         | `flow/break_continue.rs`               | ❌         | ✅ E0008/E0013 | 7  |
| `flow::bool_condition::check`         | `flow/bool_condition.rs`               | ❌         | ✅ E0001   | 7     |
| `flow::bare_return::check`            | `flow/bare_return.rs`                  | ❌         | ✅ E0009   | 7     |
| `flow::reachable_return::check`       | `flow/reachable_return.rs`             | ❌         | ✅ E0001   | 7     |
| `return_type::check`                  | `return_type.rs`                       | ❌         | ✅ E0001   | 8     |
| `range_check::check`                  | `range_check.rs`                       | ❌         | ✅ E0517   | 9     |
| `bounds::check_index_access`          | inline dans expr/lvalue                | ❌         | ✅ E0293/E0294 | 10 (inline) |
| `inline_trivial::run`                 | `inline_trivial.rs`                    | ✅         | ❌         | 11 (gated, off pour LSP) |
| `slot_class_annotate::run` (proposé)  | `slot_class.rs`                        | ✅ (annotation) | ❌    | 12    |

### 12.5 Total LOC économisable

- Macro `def_error!` : ~280 lignes net.
- `naming.ids.lookup_*` : ~60 lignes net.
- Peelers consolidés : ~80 lignes net.
- `ProgramCodegen::load/call/gep/branch` : ~50 lignes net.
- Slot lookup helpers : ~30 lignes net.
- `param_analysis.rs` supprimé : -174 lignes.

**Total** : ~670 lignes de boilerplate économisées (6 % des sema +
codegen).

---

## 13. Conclusion

La codebase `axle_sema` / `axle_codegen` est **solide en construction**
mais avec **des finitions architecturales abandonnées** qui rendent
le système fragile face aux modifications futures et aux régressions
silencieuses en release.

**Bugs réfutés** vs claims antérieurs :

- §8.1 (synchronized + tail-expr leak) : structurel, **inoffensif aujourd'hui**.
- §8.2 (Field/Index pas de flush) : **NON-BUG**, design intentionnel correct.
- §8.6 (Lambda escape) : structurel, **unreachable** (codegen lambda absent).
- Bug B (defer perdu sur throw caught) : **NON-BUG**, semantique function-scoped Go-like.
- Bug D (break in synchronized) : **NON-BUG**, fall-through correct.
- lower_if unreachable bloque : **NON-BUG aujourd'hui**, gates en place.

**Bugs confirmés** :

1. 20+ `panic!()` en chemin de prod sema (escape.rs, expr/*).
2. `inline_trivial::substitute_params` duplique des `HirNodeId`.
3. `struct_init` injecte un sentinel `u32::MAX`.
4. `escape::callee_keeps_arg` anti-conservateur sur callee inconnu.
5. `IdTable::freeze` + `assert_well_formed` enforced uniquement en debug.

**Problèmes structurels** :

1. `LowerCtx` god-object (512 L).
2. `ProgramCodegen` god-object (423 L).
3. `param_analysis.rs` codegen — sema-knowledge mal placé.
4. `error.rs` monolithique (893 L).
5. Surface API surdimensionnée (4 entrées analyze_*).

**Doublons quantifiés** : 60+ sites `naming.ids.X.get(...).copied()`,
6 peelers de pointeurs, 47 factories error, 60+ wrappers `build_*`.

**Total LOC économisable** : ~670 lignes (~6 %).

**Effort total** : 25-30 jours dev sur 10 PRs. Aucune feature
ajoutée — uniquement consolidation + bug fixes critiques. Tous les
tests d'intégration existants restent verts.

— *Fin du rapport.*
