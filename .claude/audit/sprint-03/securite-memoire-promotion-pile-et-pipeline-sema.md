# Sécurité mémoire de la promotion sur pile & ordonnancement du pipeline sema

> **✅ CLOS (re-vérifié 2026-06-19) — tous les findings landés.** Le corps
> ci-dessous est conservé comme mémoire de l'analyse ; il ne décrit plus l'état
> courant du code, qui a intégré les correctifs :
>
> - **BUG-01** (promotion pile/arène non-saine via `match` / `??`) — **LANDÉ.**
>   Les deux collecteurs routent désormais toute forme conditionnelle-par-valeur
>   (`Block` / `If` / `Ternary` / `Match` / `NullCoalesce`) par un classifieur
>   unique `HirExpr::as_control_flow()` + `for_each_branch`
>   (`escape/collector.rs:189`, `escape/arena/escape.rs:273`) — impossible
>   d'oublier une variante (un nouvel `HirExprKind` conditionnel doit s'ajouter
>   au classifieur). Pinné par `returned_heap_alloc_via_match_arm_stays_heap_alloc`
>   et `returned_heap_alloc_via_null_coalesce_stays_heap_alloc` (`escape/tests.rs`).
> - **BUG-02** (phases tardives non gardées) — **LANDÉ.** Une 2ᵉ garde
>   `if self.errors.is_empty()` (`pipeline/orchestrate.rs:181`) entoure
>   `lower_async` / `run_post_check` / `run_analyses` / `assert_invariants` ;
>   `run_ffi_string_ownership` reste inconditionnel par design (read-only,
>   documenté in-situ).
> - **HARD-02** (`Defer` no-op sur pile vide) — **LANDÉ.**
>   `stmt/dispatcher.rs` lève `internal_err(msg::DEFER_WITHOUT_FRAME)` sur la
>   branche `None` au lieu de perdre le defer silencieusement.
> - **TEST-01 / garde d'exhaustivité** — **LANDÉ** (cf. les tests de non-régression
>   ci-dessus ; le classifieur `as_control_flow` est la garde structurelle).
> - **HARD-01** (couverture exceptions nom↔id) — durcissement traité : invariant
>   documenté (`docs/sema/checks/exception-and-return.md`,
>   `docs/codegen/lowering/exceptions.md`) + test cross-module
>   `compile_pass/exceptions/user_subtype_stdlib_caught_by_parent.axle`.
>
> Le calibrage « sain » de §5 reste exact.
>
> ---
>
> Périmètre audité : `crates/axle_sema` (≈ 47 k LOC / 256 fichiers) et
> `crates/axle_codegen` (≈ 27 k LOC / 178 fichiers), docs `.claude/docs/{overview,sema,codegen,memory}`,
> et les 27 gardes CI `tools/check_*.sh`.
> Objectif de la passe : **consolidation, zéro feature**, traque de bugs
> structurels / algorithmiques / mémoire, avec priorité absolue à la sûreté
> des pointeurs.

---

## 0. Verdict honnête

La base est **mûre et déjà fortement auditée**. Les 27 gardes CI passent toutes
(aucun `unwrap`/`panic!`/`unreachable!` en production, dispatchers exhaustifs sans
bras `_`, couches respectées R-01…R-08, chaînes de constantes centralisées,
fichiers ≤ 450 lignes de prod). Les classes de bugs « grossières » sont éliminées.

Ce rapport ne prétend donc **pas** lister des dizaines de faux problèmes : il
documente les défauts **réels** trouvés, dont **un bug de sécurité-mémoire
confirmé** (use-after-return) qui est exactement la catégorie « aucune merde à
propos des pointeurs » à éradiquer.

### Tableau de synthèse

| ID | Gravité | Sujet | Statut | Impact |
|----|---------|-------|--------|--------|
| **BUG-01** | 🔴 HAUTE | Échappement non détecté à travers `Match` et `??` (NullCoalesce) → promotion pile erronée | **Confirmé, non testé** | Pointeur de pile pendant retourné à l'appelant (UB), fuite/UAF en variante arène |
| **BUG-02** | 🟠 MOYENNE | Phases post-checks / analyses / `assert_invariants` exécutées **après** des erreurs bloquantes | **Confirmé** | Travail inutile sur HIR invalide ; risque de panic d'assertion en build debug |
| HARD-01 | 🟡 Durcissement | Couverture des exceptions vérifiée par **nom** (sema) vs par **TypeId** (codegen) | Latent (atténué) | Cohérence fragile si évolution du modèle ; pas un bug aujourd'hui |
| HARD-02 | 🟡 Durcissement | `Defer` avec pile de defer vide → no-op silencieux | Non atteignable | Viole « ne jamais laisser place à l'imprévu » |
| TEST-01 | 🟡 Couverture | Aucun test n'exerce le retour d'une alloc via `match`/`??` | — | BUG-01 serait passé inaperçu indéfiniment |

---

## 1. Méthodologie

1. Extraction + lecture des docs d'architecture (`overview/{philosophy,pipeline,crate-layout}`,
   `sema/pipeline/overview`, `codegen/lowering/exceptions`, `memory/ownership/escape-analysis`).
2. Exécution des **27 gardes CI** → toutes vertes.
3. Lecture ciblée des chemins à plus haut risque mémoire :
   - dispatchers `expr`/`stmt` du codegen (exhaustivité) ;
   - gardes arithmétiques (div signée, `INT_MIN/-1`, div flottante, lanes SIMD) ;
   - chemin `arr[i]` (GEP + bornes) ;
   - **analyse d'échappement + promotion pile/arène** (`hir_passes/escape/`) ;
   - **insertion des libérations** (`hir_passes/drop_insertion/`) ;
   - **lowering des exceptions** (`hir_codegen/exceptions/`) ;
   - orchestrateur du pipeline (`hir_builder/pipeline/orchestrate.rs`).
4. Vérification **croisée** : pour chaque hypothèse de bug, je confronte deux
   passes qui doivent s'accorder sur le même fait (ici : « cette valeur
   échappe-t-elle ? »). Le désaccord entre `escape` et `drop_insertion` est ce
   qui prouve BUG-01.

Ce que je n'ai **pas** pu faire : compiler (pas de `cargo`/`rustc`/LLVM 18 dans
l'environnement). Toutes les conclusions sont par lecture statique + raisonnement
sur les invariants, pas par exécution.

---

## 2. BUG-01 — Échappement non détecté à travers `Match` et `??`

### 2.1 Symptôme

Une allocation tas (`new T()`) qui **quitte le cadre** de la fonction en transitant
par un **bras de `match`** ou par un **opérande de l'opérateur `??`** n'est pas
détectée comme « échappante ». La passe `StackPromoter` la réécrit alors en
allocation **pile** (`alloca`). Quand cette valeur est ensuite retournée (ou
stockée dans une structure de durée de vie plus longue), l'appelant reçoit un
**pointeur vers une frame déjà dépilée** → comportement indéfini (lecture/écriture
de mémoire réutilisée).

### 2.2 Reproductions minimales

```axle
// (a) retour direct d'une alloc tas via un match — alloc directe
fn make(kind : i32) : Shape {
    return match kind {
        0 => new Circle(),     // ← promu pile à tort
        _ => new Square(),     // ← promu pile à tort
    };
}
// L'appelant reçoit &frame.Circle / &frame.Square : pendant.

// (b) via un local lié à une alloc tas, transitant par un bras de match
fn pick(kind : i32) : Node {
    let a = new Node();        // l'origine n'est PAS marquée échappante
    let b = new Node();
    return match kind { 0 => a, _ => b };   // ← a et b promus pile à tort
}

// (c) via l'opérateur de coalescence nulle
fn resolve(maybe : Node?) : Node {
    return maybe ?? new Node();  // le `new Node()` de droite est promu pile à tort
}
```

### 2.3 Racine du défaut

`EscapeCollector` (`crates/axle_sema/src/hir_passes/escape/collector.rs`) marque
les allocations échappantes à des **points de flux de valeur précis**, pas à
chaque lecture. Son défaut par défaut est « ne rien marquer » — c'est ce qui
permet la promotion. Il faut donc *énumérer* chaque position où une valeur peut
s'échapper. Or l'énumération est **incomplète** :

`mark_if_heap` (collector.rs:47) ne descend que dans :

```
HeapAlloc        → insère l'id
Cast(inner)      → récursion
Local(id)        → marque l'origine (via OriginMap)
AddrOf(inner)    → récursion
_                → rien                ← Match, NullCoalesce, Block, … tombent ici
```

`EscapeCollector::visit_expr` (collector.rs:94) ajoute des marquages pour :
`Call(args retenus)`, `*Alloc(args)`, `StructInit(champs)`,
`ArrayInit`/`TupleInit(éléments)`, `ArrayRepeat(value)`,
`Assign`/`Compound` vers cible non-locale, `ShareOwned`, `Spawn`,
et — **collector.rs:178-180** :

```rust
HirExprKind::Ternary(c) | HirExprKind::If(c) => {
    self.mark_if_heap(&c.then_expr);
    self.mark_if_heap(&c.else_expr);
}
```

👉 **Il n'existe aucun bras `HirExprKind::Match` ni `HirExprKind::NullCoalesce`
dans `visit_expr`, ni dans `mark_if_heap`.** Pourtant `HirMatchArm.body` est un
`HirExpr` à part entière (`axle_hir/src/expr/payloads.rs:330`) et le visiteur
descend bien dedans (`walk_hir_match_arm` → `visit_expr(&arm.body)`,
`axle_hir/src/visitor/visit.rs:362`). Mais une fois dans le bras, un `Local(p)`
nu tombe dans le `_ => {}` de `visit_expr` : il n'est jamais transmis à
`mark_if_heap`. Donc ni l'origine de `p`, ni un `new T()` direct en bras, ne sont
ajoutés à l'ensemble échappant.

`StackPromoter::visit_expr` (`promoter.rs`) réécrit ensuite **inconditionnellement**
tout `HeapAlloc` dont l'id n'est pas dans l'ensemble échappant :

```rust
let is_promotable = matches!(&expr.kind, HirExprKind::HeapAlloc(_))
    && !self.escaped.contains(&expr.id)
    && !is_stdlib_handle;
```

### 2.4 Preuve croisée (le point décisif)

La sûreté de la promotion pile repose sur un **accord** entre deux passes : si
une valeur échappe, `escape` doit la garder sur le tas **et** `drop_insertion`
doit ne pas la libérer avant le retour. Or ici les deux passes **se contredisent** :

| Passe | Cas `return match k { _ => p }` (p = `new T()`) | Verdict |
|-------|-----|---------|
| `drop_insertion::ExitEscapeCollector` (`collectors.rs:127`) | défaut = marquer **tout** `Local` lu dans la valeur de retour comme *escaping* (descend dans les bras de match via le `_ => walk_hir_expr`) | **« p échappe → ne pas libérer »** ✅ |
| `escape::EscapeCollector` (`collector.rs`) | défaut = ne marquer qu'aux positions énumérées ; `Match` absent | **« p n'échappe pas → pile »** ❌ |

Résultat combiné : `drop_insertion` (à raison) **ne libère pas** `p`, donc pas de
double-free… mais `escape` met `p` **sur la pile** et le retourne. L'objet pile
n'est ni libéré ni valide après le retour : **pointeur pendant**. Le fait que les
deux passes divergent sur exactement le même fait est la signature du bug.

`ExitEscapeCollector` est *conservateur-sûr* (il sur-marque, au pire on garde
freeable un local qui ne devait pas l'être → pas d'UB). `EscapeCollector` est
*optimiste* (il sous-marque → promotion → UB). C'est l'asymétrie à corriger.

### 2.5 Rayon de blast

La même tache aveugle `If/Ternary`-uniquement existe dans la passe arène
(`escape/arena/escape.rs:233-238`, `FrameWalker`). Conséquences par chemin :

- **Promotion pile (collector.rs)** — *dangereuse* : toute alloc en bras de
  `match` / opérande de `??` dont la valeur échappe (return, throw, champ,
  tableau, tuple, arg `own`, `spawn`, `Shared::wrap`) → `alloca` → UAF/return-pendant.
- **Promotion arène (arena/escape.rs)** — *moins* exposée mais réelle : un
  objet `HeapOwned<class>` qui devrait rester tas (car le dtor du conteneur le
  `free`) mais qui transite par un `match` vers un stockage frame-échappant peut
  être promu arène et libéré au reset de l'arène alors qu'il est encore
  référencé. En pratique souvent masqué parce que la passe pile (boguée) a déjà
  réécrit le nœud avant que l'arène le voie — mais le correctif doit toucher les
  deux fichiers.

Probabilité d'occurrence : **élevée**. Une fonction *factory* qui renvoie
`match kind { … => new X() }` est un idiome courant et naturel dans un langage à
la TypeScript.

### 2.6 Correctif proposé (conservateur, cohérent avec le style maison)

Aligner `Match` et `NullCoalesce` sur le traitement existant de `If/Ternary`,
dans **les deux** collecteurs. C'est volontairement **pessimiste** (aucune alloc
en bras de match ne sera plus jamais promue pile/arène, exactement comme
aujourd'hui pour `If/Ternary`) — ce qui est le bon compromis pour une passe
« consolidation, sûreté d'abord ».

`crates/axle_sema/src/hir_passes/escape/collector.rs`, dans `visit_expr` :

```rust
// À ajouter à côté du bras Ternary | If existant.
HirExprKind::Match(m) => {
    for arm in &m.arms {
        self.mark_if_heap(&arm.body);
    }
}
HirExprKind::NullCoalesce(nc) => {
    self.mark_if_heap(&nc.lhs);
    self.mark_if_heap(&nc.rhs);
}
```

`crates/axle_sema/src/hir_passes/escape/arena/escape.rs`, dans le `match` de
`FrameWalker` (à côté de `Ternary | If` qui appelle `mark_frame`) :

```rust
HirExprKind::Match(m) => {
    for arm in &m.arms {
        self.mark_frame(&arm.body);
    }
}
HirExprKind::NullCoalesce(nc) => {
    self.mark_frame(&nc.lhs);
    self.mark_frame(&nc.rhs);
}
```

> Note de robustesse structurelle : ce bug est typiquement *celui qu'un bras `_`
> masque*. `walk_hir_expr` est exhaustif (sinon ça ne compilerait pas), mais les
> **collecteurs d'échappement** consomment les variantes via un `match … { … _ => {} }`
> dans `visit_expr`. Tout nouvel `HirExprKind` porteur de flux de valeur (un
> futur `let-else`, un `try-expr`, etc.) retombera silencieusement dans ce `_`.
> Voir §6 (recommandation d'un test-garde de non-régression + d'un commentaire
> d'invariant au-dessus du `_`).

### 2.7 Tests de non-régression à ajouter

Dans `crates/axle_sema/src/hir_passes/escape/tests.rs` (le harnais existe déjà,
voir `returned_heap_alloc_stays_heap_alloc`) :

```
returned_heap_alloc_via_match_arm_stays_heap_alloc      // repro (a)
returned_local_via_match_arm_keeps_origin_heap          // repro (b)
returned_heap_alloc_via_null_coalesce_stays_heap_alloc  // repro (c)
match_arm_alloc_not_escaping_is_still_promotable         // garde la pré-promotion locale
```

Chacun construit un `HirBlock` avec l'alloc en bras de `match` / opérande de `??`
en position de retour, lance `promote_stack_allocations`, puis **asserte que le
nœud reste `HeapAlloc`** (et non `StackAlloc`). Le dernier test verrouille qu'on
ne *régresse pas* l'optimisation pour les `match` purement locaux — mais avec le
correctif pessimiste proposé, ce test devra accepter que l'alloc reste tas (à
documenter comme conscient).

---

## 3. BUG-02 — Phases tardives non gardées après une erreur bloquante

### 3.1 Constat

`crates/axle_sema/src/hir_builder/pipeline/orchestrate.rs`, méthode `run()` :

```rust
if self.errors.is_empty() {              // erreurs APRÈS lowering/freeze uniquement
    self.synthesize_destructors();
    self.run_pre_check();
    …returns_owned_string…
    …materialize_temps…
    self.run_blocking_checks();          // ← peut POUSSER des erreurs dans self.errors
    self.run_ffi_string_ownership();
    self.lower_async();                  // gardé en interne : if errors.is_empty() && …
    self.run_post_check();               // ← NON gardé
    self.run_analyses();                 // ← NON gardé
    self.assert_invariants();            // ← NON gardé (debug)
    if self.errors.is_empty() {
        return Ok(self.ctx.program);
    }
}
sort_errors(&mut self.errors);
Err(self.errors)
```

Le seul verrou `errors.is_empty()` se trouve **à la frontière de lowering**
(avant `run_blocking_checks`). Une fois que les checks bloquants signalent une
erreur (E0005, E0501, E0001…), `run_post_check` (inline_trivial, self_tail_call,
strength_reduce, licm, cse, dce, uninit_alloc, monotonic_break, auto_vectorize,
slot_class), puis `run_analyses`, puis `assert_invariants` **s'exécutent quand
même** sur un programme déjà connu invalide. Seul `lower_async` est correctement
court-circuité.

C'est par ailleurs une **dérive doc↔code** : le diagramme de
`.claude/docs/sema/pipeline/overview.md` présente les phases optimise/check/analyse
comme « gated on `errors.is_empty()` », ce qui n'est vrai que pour la première
borne.

### 3.2 Pourquoi c'est un problème

1. **Sûreté/fragilité** : les transforms post-check supposent des invariants que
   les checks bloquants sont censés garantir (p. ex. `return_widening` après
   `return_type::check`, `slot_class` sur une forme validée). Les faire tourner
   sur un HIR ayant échoué à un check, c'est leur faire analyser des formes hors
   contrat. Aujourd'hui « probablement » bénin (les erreurs bloquantes sont
   sémantiques, pas structurelles), mais non garanti par construction.
2. **`assert_invariants()` en debug** : `assert_well_formed` / `assert_analyses_ran`
   / `validate_references` tournent sur le programme erroné. Si l'une de ces
   assertions échoue (réf. pendante laissée par un check à mi-chemin, nœud
   `HirExprKind::Error` survivant…), le compilateur **panique en debug/CI** au
   lieu de rendre proprement la liste d'erreurs — exactement « laisser place à
   l'imprévu ».
3. **Coût** : on dépense des passes d'optimisation complètes (LICM, CSE,
   auto-vectorize…) sur un programme qu'on va de toute façon rejeter.

### 3.3 Correctif proposé

Garder explicitement le bloc tardif sur l'absence d'erreur post-checks. Rendre la
structure de `run()` auto-documentée :

```rust
self.run_blocking_checks();
self.run_ffi_string_ownership();         // read-only, doit tourner pour analyses_run (cf. ci-dessous)

if self.errors.is_empty() {
    self.lower_async();
    self.run_post_check();
    self.run_analyses();
    self.assert_invariants();
    return Ok(self.ctx.program);         // self.errors vide ici, garanti
}
sort_errors(&mut self.errors);
Err(self.errors)
```

Subtilité à préserver : `run_ffi_string_ownership` est documenté comme devant
tourner **inconditionnellement** pour que le bit `analyses_run.ffi_string_ownership`
soit posé même sur le chemin d'erreur (sinon `assert_analyses_ran` casserait *si*
on atteignait l'assert). Avec le correctif, l'assert ne tourne plus sur le chemin
d'erreur — donc cette contrainte disparaît et `run_ffi_string_ownership` peut
soit rester avant le garde (inoffensif), soit rentrer dans le bloc gardé. À
trancher en relisant les autres consommateurs du bit. Le point clé : **plus aucune
transformation/analyse/assertion ne doit s'exécuter une fois `self.errors` non vide.**

---

## 4. Durcissements (pas des bugs aujourd'hui, mais à verrouiller)

### HARD-01 — Couverture des exceptions : nom (sema) vs id (codegen)

`hir_checks/exception_check.rs` décide la **couverture** des exceptions vérifiées
par correspondance de **noms** (`HashSet<String>`, `is_covered_chain`,
`CHECKED_EXCEPTION_NAMES`). Le codegen (`exceptions/dispatch.rs`) décide la
**capture** par **fermeture de sous-classes en `TypeId`**
(`HirProgram::catch_closure`). Deux modèles d'identité pour le même concept.

Pourquoi ce n'est **pas** un bug aujourd'hui : la porte `class_is_throwable(id)`
(id-based) garde *à la fois* `throw` et `catch` en amont du matching par nom — un
`class IOException {}` utilisateur qui n'`extends` pas un root `Throwable` est
rejeté (`throw_non_exception` / `catch_non_throwable`) avant d'atteindre le
matching par nom. Et le cas inter-module (id stdlib ≠ id programme) est déjà
réconcilié côté codegen via `axle_native_throw(name, …)` (throw.rs). Les deux
systèmes coïncident donc en pratique.

Recommandation : **documenter l'invariant** « la membership *checked* et la
couverture *catch* doivent rester équivalentes entre le check nom-based de sema et
le dispatch id-based du codegen », et idéalement ajouter un test qui croise un
sous-typage utilisateur d'une exception stdlib (`class MyIO extends IOException`)
attrapé par `catch e : Exception` — pour figer que nom et id restent alignés si
le modèle d'exceptions évolue.

### HARD-02 — `Defer` : no-op silencieux sur pile vide

`hir_codegen/stmt/dispatcher.rs` :

```rust
HirStmtKind::Defer(inner) => {
    if let Some(frame) = cg.state.scopes.defer_stack.last_mut() {
        frame.push((**inner).clone());
    }
    Ok(())   // ← si defer_stack est vide, le defer est silencieusement perdu
}
```

`defer_stack` est poussé exactement une fois par fonction
(`functions/emit_body.rs:113`) et dépilé à la fin (`:131`), donc dans un corps de
fonction `last_mut()` renvoie toujours `Some` : **le cas vide n'est pas
atteignable**. Mais un `defer` perdu = une libération/ressource qui ne s'exécute
jamais (fuite, lock non relâché). Conformément à « ne jamais laisser place à
l'imprévu », remplacer le `if let Some(..)` silencieux par un `internal_err`
explicite sur la branche `None` (le coût est nul sur le chemin nominal et tout
futur refactor qui casserait la discipline push/pop échouerait bruyamment au lieu
de fuir).

---

## 5. Ce qui a été vérifié et jugé **sain** (pour cadrer le périmètre)

Documenté pour montrer que l'absence de findings dans ces zones est *constatée*,
pas *supposée* :

- **Exhaustivité des dispatchers** : `expr/dispatcher.rs` et `stmt/dispatcher.rs`
  matchent tous les `HirExprKind` / `HirStmtKind` sans bras `_` ; toute nouvelle
  variante casse la compilation. Les arms « pending » renvoient un
  `internal_err`/`unsupported` ciblé, jamais un walk silencieux.
- **Gardes arithmétiques** (`ops/arith.rs`) : div/rem signés gardés contre
  `r==0` **et** `INT_MIN/-1` ; div flottante gardée contre `±0.0` (avec `OEQ`,
  laissant passer `NaN` à dessein) ; variante SIMD garde chaque *lane* via
  `llvm.vector.reduce.or`. Le type system n'ayant **que** des entiers signés,
  l'usage systématique des builders signés est correct ; `Char` (codepoint 32 b,
  ≤ 0x10FFFF) reste positif donc sûr en comparaison signée.
- **Bornes `arr[i]`** (`mem/index/gep.rs`) : un seul `icmp uge idx, len`
  couvre les deux bornes (un indice négatif sext/zext devient un très grand
  non-signé ≥ len) ; le choix zext/sext n'affecte pas la sûreté car les deux
  rendent un négatif « grand ». GEP `inbounds` correctement gardé par le piège
  préalable.
- **Modèle d'exceptions (polling MVP)** : prise de l'exception en SSA *avant* de
  lancer les `finally` (évite la ré-observation via le poll d'un appel dans le
  `finally`), supersession correcte d'un `finally` qui sort abruptement,
  ré-émission des cleanups de site d'appel sur l'arête de propagation prouvée
  disjointe du chemin normal. Chemin dense mais cohérent.
- **`drop_insertion`** : raisonnement anti-double-free explicite (alias d'array
  via `OriginMap`/`owned_origins`, `transition_consumed`, `moved_out`,
  `explicit_freed`), hoisting POD du résultat de bloc/return avant les frees.
  `ExitEscapeCollector` conservateur-sûr (cf. §2.4).

---

## 6. Lacunes de couverture de tests

| Zone | Couvert aujourd'hui | Manquant (à ajouter) |
|------|---------------------|----------------------|
| Promotion pile | non-retour, retour direct, arg borrowed/own, assign index/deref/local | **retour via `match` / `??`** (TEST-01, cf. §2.7) |
| Pipeline gating | — | un test asserte que `run_post_check`/`analyses`/`assert_invariants` **ne tournent pas** après une erreur bloquante (p. ex. via un compteur de passes ou un programme E0005 + vérif. que les bits `analyses_run` post-check restent à 0) |
| Exceptions nom↔id | dispatch sous-classes id-based | sous-typage utilisateur d'une exception **stdlib** attrapé par un parent (HARD-01) |
| `Defer` | flush LIFO nominal | (après correctif HARD-02) test que le chemin `None` renvoie `internal_err` plutôt que de perdre le defer |

Recommandation transverse : ajouter un **test-garde d'exhaustivité** pour les
collecteurs d'échappement. Puisque `visit_expr` y consomme les variantes via un
`match … _ => {}`, poser au-dessus du `_` un commentaire d'invariant + un test
qui, pour *chaque* variante de `HirExprKind` produisant une valeur, construit un
retour de cette variante portant une alloc et asserte que l'alloc reste tas.
C'est le filet qui aurait attrapé BUG-01.

---

## 7. Architecture corrigée du sous-système échappement → promotion → drop

Le sous-système est correct dans sa **structure** ; le défaut est une **omission
de cas** dans un seul nœud. Le schéma ci-dessous montre le flux réel et marque le
point de correction.

```
                      crates/axle_sema/src/hir_passes/
                      ──────────────────────────────────────────────
   AST→HIR lowering
        │  (HeapAlloc partout : décision de tier non encore prise)
        ▼
   ┌─────────────────────────────────────────────────────────────────┐
   │  run_pre_check  (pipeline.rs)                                     │
   │     const_fold → peephole → escape::promote_stack_allocations     │
   └─────────────────────────────────────────────────────────────────┘
                                   │
        escape/mod.rs :: promote_stack_allocations(program)
                                   │
        build_lookup_tables(program)  ──►  (CalleeOwnershipMap, MethodFidMap)
                                   │              partagés avec drop_insertion
              ┌────────────────────┴─────────────────────┐
              ▼                                           ▼
   ┌───────────────────────┐                 ┌─────────────────────────┐
   │ PASSE 1 : pile        │                 │ PASSE 2 : arène         │
   │ par fonction :        │   (sur les      │ promote_arena_alloc...  │
   │                       │    survivants)  │ FrameWalker             │
   │ collect_escaped_block │ ───────────────►│ collect_frame_escape    │
   │   = EscapeCollector   │                 │  (arena/escape.rs)      │
   │     visit_stmt/expr/  │                 │                         │
   │     block + mark_if_  │                 │  ⚠ MÊME tache aveugle   │
   │     heap              │                 │     If/Ternary only     │
   │                       │                 │     → ajouter Match/??  │
   │ ⚠ TACHE AVEUGLE       │                 └─────────────────────────┘
   │   Match / NullCoalesce│
   │   non énumérés        │  ◄── POINT DE CORRECTION BUG-01
   │      (collector.rs    │
   │       :178 = If/Tern.;│
   │       rien après)     │
   │                       │
   │ StackPromoter         │
   │   réécrit             │
   │   HeapAlloc→StackAlloc │
   │   si ∉ escaped         │
   └───────────────────────┘
              │
              ▼  HIR : HeapAlloc / StackAlloc / ArenaAlloc / SharedAlloc
   ┌─────────────────────────────────────────────────────────────────┐
   │  run_blocking_checks  (checks_run.rs, ordre = donnée)            │
   │     ownership::check                                              │
   │     ⟂ refcount_balance::run                                       │
   │     ⟂ drop_insertion::run  ◄── doit S'ACCORDER avec escape sur    │
   │           collectors.rs : ExitEscapeCollector (conservateur-sûr)  │
   │           = "p en bras de match RETOURNÉ ⇒ échappe ⇒ pas de free" │
   │     exception_check / flow / return_type / …                     │
   └─────────────────────────────────────────────────────────────────┘
              │
              ▼
   codegen : alloc/heap.rs::lower_alloc  (dispatch sur AllocKind)
      HeapAlloc  → malloc / huge_alloc
      StackAlloc → alloca         ◄── reçoit à tort l'alloc échappante (BUG-01)
      ArenaAlloc → axle_arena_allocate
      SharedAlloc→ axle_shared_alloc
```

**Invariant à graver (et à tester) :** pour toute expression `E` produisant une
valeur, l'ensemble « E peut échapper le cadre » calculé par `EscapeCollector`
doit être un **sur-ensemble** de l'ensemble symétrique calculé conservativement
par `drop_insertion::ExitEscapeCollector`. Tant que `escape` est *plus optimiste*
que `drop_insertion` sur une variante (ici `Match`/`??`), il y a une fenêtre
d'UB. Le correctif §2.6 rétablit `escape ⊇ drop_insertion`.

---

## 8. Plan algorithmique complet — arbre d'appel de la décision de tier

Objectif : que **chaque cas** d'expression soit traité explicitement, sans laisser
de variante au hasard. Voici l'arbre d'appel cible (après correctif), avec le
verdict pour chaque famille de nœud.

```
promote_stack_allocations(program)
├─ build_lookup_tables(program) -> (callee_ownership, method_fids)
├─ pour chaque function non-async :
│   ├─ escaped = collect_escaped_block(body, callee_ownership, method_fids)
│   │   └─ EscapeCollector.visit_block(body)
│   │       ├─ visit_block(b):
│   │       │     mark_if_heap(b.result)            # résultat de bloc = valeur sortante
│   │       │     walk_hir_block(b)
│   │       ├─ visit_stmt(s): selon s.kind
│   │       │     Return(Some e)      → mark_if_heap(e)
│   │       │     Throw(t)            → mark_if_heap(t.value)
│   │       │     SuperCall(sc)       → ∀ arg: mark_if_heap(arg)
│   │       │     TryResources(tr)    → ∀ r: mark_if_heap(r.init)
│   │       │     (autres stmts)      → walk
│   │       └─ visit_expr(e): selon e.kind
│   │             Call(c)             → ∀ arg retenu (callee_retains_arg): mark_if_heap
│   │             HeapAlloc|StackAlloc|SharedAlloc|ArenaAlloc(a)
│   │                                 → ∀ arg de a: mark_if_heap   # l'alloc elle-même
│   │                                                              # est marquée par son
│   │                                                              # contexte parent
│   │             StructInit(s)       → ∀ champ: mark_if_heap
│   │             ArrayInit|TupleInit → ∀ élément: mark_if_heap
│   │             ArrayRepeat{value}  → mark_if_heap(value)
│   │             Assign→non-local    → mark_if_heap(value)
│   │             Compound→non-local  → mark_if_heap(value)
│   │             ShareOwned(inner)   → mark_if_heap(inner)
│   │             Spawn(inner)        → mark_if_heap(inner) (+ args si Call)
│   │             If|Ternary(c)       → mark_if_heap(then) ; mark_if_heap(else)
│   │  ★ NOUVEAU  Match(m)            → ∀ arm: mark_if_heap(arm.body)
│   │  ★ NOUVEAU  NullCoalesce(nc)    → mark_if_heap(nc.lhs) ; mark_if_heap(nc.rhs)
│   │             (Local/Param/Field/Index/TupleAccess/SafeField/Cast/AddrOf/…)
│   │                                 → walk (pas un point d'échappement direct ;
│   │                                          l'origine d'un Local est gérée par
│   │                                          mark_if_heap(Local) quand il APPARAÎT
│   │                                          dans un point d'échappement ci-dessus)
│   │       et mark_if_heap(e) (le « peeler de valeur ») :
│   │             HeapAlloc           → escaped.insert(e.id)
│   │             Cast(inner)         → mark_if_heap(inner)
│   │             Local(id)           → si origine connue: escaped.insert(origine)
│   │             AddrOf(inner)       → mark_if_heap(inner)
│   │  ★ NOUVEAU  Match(m)            → ∀ arm: mark_if_heap(arm.body)
│   │  ★ NOUVEAU  NullCoalesce(nc)    → mark_if_heap(lhs) ; mark_if_heap(rhs)
│   │             Block(b)            → mark_if_heap(b.result)   # cohérence avec visit_block
│   │             (autres)            → rien
│   └─ StackPromoter::new(escaped, stdlib_handle_classes).visit_block(body)
│         pour chaque HeapAlloc e:
│           si e.id ∉ escaped ET e.ty ∉ stdlib_handle_classes:
│               e.kind = StackAlloc(payload)
└─ promote_arena_allocations(program, callee_ownership, method_fids)
      FrameWalker (arena/escape.rs) : MÊME énumération, avec mark_frame,
      ★ NOUVEAU pour Match / NullCoalesce.
```

> Pourquoi ajouter `Match`/`??` aux **deux** fonctions (`visit_expr` *et*
> `mark_if_heap`) ? `visit_expr` couvre le cas où le `match` est lui-même un nœud
> visité (ex. `let x = match … ; … ; return x`-style ou `match` imbriqué) ;
> `mark_if_heap` couvre le cas où le `match` est *directement* la valeur d'un
> point d'échappement (`return match …`, `field = match …`), où c'est
> `mark_if_heap(match)` qui est appelé, pas `visit_expr(match)` d'abord. Les deux
> chemins existent (cf. `If/Ternary` qui n'est couvert *que* par `visit_expr`,
> d'où sa survie malgré l'absence dans `mark_if_heap` — `Match` doit être plus
> robuste car il peut arriver par les deux portes). Mettre les deux est la
> ceinture **et** les bretelles.

---

## 9. Plan d'action priorisé

| Ordre | Action | Fichier(s) | Effort |
|------:|--------|-----------|--------|
| 1 | Corriger BUG-01 : ajouter `Match` + `NullCoalesce` à `visit_expr` **et** `mark_if_heap` | `escape/collector.rs` | XS |
| 2 | Étendre le correctif à la passe arène | `escape/arena/escape.rs` | XS |
| 3 | Ajouter les 4 tests de non-régression escape | `escape/tests.rs` | S |
| 4 | Corriger BUG-02 : garder post_check/analyses/asserts sur `errors.is_empty()` | `pipeline/orchestrate.rs` | S |
| 5 | Test : aucune passe post-check après erreur bloquante | `tests/` sema | S |
| 6 | HARD-02 : `internal_err` sur la branche `None` du `Defer` | `stmt/dispatcher.rs` | XS |
| 7 | HARD-01 : documenter l'invariant nom↔id + test sous-typage exception stdlib | doc + `tests/` | S |
| 8 | Commentaire d'invariant au-dessus du `_ => {}` des collecteurs + test-garde d'exhaustivité | `escape/collector.rs`, `tests.rs` | S |

**Aucune feature** dans ce plan — uniquement consolidation et fermeture de trous
de sûreté, conformément à la consigne.

---

## Annexe — Références de code (lignes)

- `escape/collector.rs:47` `mark_if_heap` ; `:178-180` bras `Ternary | If` ;
  absence de `Match`/`NullCoalesce`.
- `escape/promoter.rs` réécriture inconditionnelle `HeapAlloc → StackAlloc`.
- `escape/mod.rs::promote_stack_allocations` orchestration des 2 passes.
- `escape/arena/escape.rs:233-238` `FrameWalker` `Ternary | If` only.
- `drop_insertion/collectors.rs:127` `ExitEscapeCollector` (conservateur-sûr).
- `axle_hir/src/expr/payloads.rs:330` `HirMatchArm.body : HirExpr`.
- `axle_hir/src/visitor/visit.rs:362` `walk_hir_match_arm` → `visit_expr(arm.body)`.
- `hir_builder/pipeline/orchestrate.rs::run` gating tardif.
- `hir_codegen/stmt/dispatcher.rs` bras `Defer` (no-op silencieux).
- `hir_codegen/functions/emit_body.rs:113/131` push/pop `defer_stack`.
