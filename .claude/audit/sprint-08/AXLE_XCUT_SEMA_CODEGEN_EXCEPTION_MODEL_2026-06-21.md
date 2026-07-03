# Audit transversal — `may_throw` & le modèle d'unwind (sema décide, codegen lit)

> **Re-vérification 2026-07-04 (HEAD ad2658d1).** Les 5 findings — dont le S1
> (exception avalée via `new Foo()`) — sont **RÉSOLUS**. Statut détaillé +
> preuves fichier:ligne sous chaque finding.

**Thématique** : le contrat `may_throw` entre sema et codegen — quelle fonction peut
propager une exception, qui décide du teardown sur l'arête d'unwind, et l'identité
d'exception cross-module. Périmètre : `axle_sema/src/hir_analyses/{may_throw,call_effects,cold_fn}.rs`,
`axle_sema/src/hir_checks/exception_check.rs`, `axle_codegen/src/hir_codegen/exceptions/*`,
`alloc/heap.rs`, `concurrency/await_op.rs`, et les requêtes `axle_hir::program`.

**Sévérité dominante** : **S1** — un finding de sûreté de flot (exception silencieusement
avalée, le `catch` censé matcher ne se déclenche jamais) causé par un trou de propagation
du fixpoint `may_throw` sur la forme `new Foo()`.

**Risque de régression des corrections proposées** : faible à modéré. Les corrections F1/F2
*élargissent* la propagation/couverture (elles rendent plus de fonctions `may_throw` et
émettent plus de polls / plus de diagnostics E0005) — strictement plus sûr, mais peut
faire passer au rouge des `compile_pass` qui s'appuyaient (à tort) sur le silence
actuel : à valider sur le corpus. F3/F4/F5 sont iso-sémantiques pures (dé-duplication,
doc, test).

---

## Cartographie saine (pour calibrer — ne PAS « corriger »)

Avant les bugs, ce qui est correct et qu'il ne faut pas casser :

- **L'algorithme du fixpoint `may_throw::compute`** est propre : un seul body-walk par
  fonction, graphe d'appel inverse, worklist `O(N+E)`, chaque `FunctionId` enfilé au plus
  une fois. La justification anti-quadratique (module-doc l. 36-45) est exacte.
- **Le classement des `native fn` par leur clause `throws` déclarée** (pas worst-case) est
  sound : le contrat FFI est gardé par `axle_stdlib/build.rs` et la ré-résolution
  `resolve_throws_names` côté user-compilation (`type_ref.rs` l. 127-149) garde le `throws`
  vivant à travers la frontière de sérialisation.
- **L'identité d'exception cross-module** via `axle_native_throw(name, message)`
  (`throw.rs` l. 87-101) est la bonne pivot : le throw d'une classe stdlib route par le
  registre nom→id du runtime, donc le `catch` côté user matche par id-user quelle que soit
  le module émetteur. Le poll post-call lit `CURRENT_EXCEPTION_CLASS_ID` (= id-user du
  runtime), cohérent avec la closure `catch` (id-user). **Sound.**
- **La prise d'exception en SSA avant tout `finally`** dans `post_call_check.rs` l. 72-97
  (lire `class_id` non-clearant puis `take_exception` clearant *avant* de lancer le
  `finally`) évite qu'un appel dans le `finally` ré-observe l'exception pendante via son
  propre poll. Raisonnement subtil et correct.
- **`unwind_chain::run`** est un vrai SSOT (defers → synchronized → ffi-strings → arena),
  partagé par `lower_throw` / `emit_unwind_propagation` / `rethrow_exception`. Ordre aligné
  sur la sortie propre. Bien.
- **`InterfaceMethod` traité conservativement** (`may_throw` → `unresolvable = true`,
  `call_effects` → `preserves_caller_locals = false`, et `interface_dispatch.rs` l. 123
  poll *toujours*). Les trois côtés s'accordent : l'appel d'interface est instrumenté.
- **`cold_fn`** est advisory (attribut LLVM `cold`) ; son wildcard `_ => None` (l. 94) est
  correct par construction (prédicat conservateur, pas un dispatcher) et documenté comme tel.

---

## Findings

### Finding 1 — `new Foo()` dont le ctor `throws` ne taint PAS la fonction englobante dans `may_throw` → exception avalée chez l'appelant  **[S1]** — **RÉSOLU (2026-07-04)**

> **Résolution.** La correction proposée est appliquée, en mieux : le
> `BodyScanner` de `may_throw` porte `record_ctor_edge(ty)`
> (`crates/axle_sema/src/hir_analyses/may_throw.rs:191-201` — ctor trouvé →
> `callees.insert` ; handle-class sans `ctor_of` → no-op, le `_new` synthétisé
> est `throws`-free ; miss réel → `unresolvable`), invoqué dans `visit_expr`
> via le classifieur central `expr.allocation_ctor_type()`
> (`may_throw.rs:225-234`) — l'ensemble des variantes d'alloc vit une seule
> fois dans `HirExpr::allocation_ctor_type` (lock-step avec `alloc_tier`),
> donc une nouvelle forme d'allocation ne peut pas silencieusement perdre
> l'arête ctor. Garde-fous de régression :
> `function_allocating_throwing_ctor_is_in_set` (`may_throw.rs:477-491`) et
> `function_allocating_nonthrowing_ctor_is_not_in_set` (`:496-506`), plus le
> sample `tests/samples/compile_pass/exceptions/s08_ctor_throw_caught_by_caller.axle`
> (le `catch` chez l'appelant tire bien). Texte d'origine conservé ci-dessous.

**Le fait.**

Côté surface, `new Foo(args)` est **toujours** abaissé en expression d'allocation
(`HeapAlloc` / `SharedAlloc` / `ArenaAlloc`, payload `HirAllocation`), **jamais** en
`HirCallTarget::Constructor` :

`crates/axle_sema/src/hir_builder/expr/mem/allocation.rs:128-160` (chemin `Heap`) construit
`HirExprKind::HeapAlloc(HirAllocation { ty, args, … })`. Le payload `HirAllocation`
(`crates/axle_hir/src/expr/payloads.rs:27-37`) ne porte **aucun `FunctionId` de ctor**.

Or le scanner du fixpoint `may_throw` ne regarde QUE `HirExprKind::Call` :

```rust
// crates/axle_sema/src/hir_analyses/may_throw.rs:217
if let HirExprKind::Call(call) = &expr.kind {
    match &call.target {
        HirCallTarget::Constructor(type_id) => match self.ctor_lookup.get(type_id) { … }
        …
    }
}
walk_hir_expr(self, expr);   // recurse dans les args, mais l'arête ctor de l'alloc est invisible
```

Les variantes `HeapAlloc` / `SharedAlloc` / `ArenaAlloc` ne sont jamais traitées comme une
arête d'appel vers le ctor. **Aucune** autre passe ne compense (vérifié :
`hir_analyses/*` ne touche les allocs que pour arena/routing/signedness ;
`grep HirExprKind::(HeapAlloc|SharedAlloc|ArenaAlloc)` côté analyses ne renvoie rien lié à
`may_throw`).

Côté codegen, en revanche, l'allocation invoque bien le ctor et émet le poll *dans la
fonction allouante* :

```rust
// crates/axle_codegen/src/hir_codegen/alloc/heap.rs:239
if cg.callee_may_throw(ctor_fid) {
    exceptions::emit_post_call_unwind_check(cg, Some(unwind_id))?;
}
```

**Pourquoi c'est un bug (et pas seulement latent).**

Considérer :

```axle
fn make() : Foo { return new Foo(); }   // Foo.__ctor() throws (p.ex. RuntimeException)
…
try { let f = make(); } catch (e : RuntimeException) { … }
```

1. Dans `make`, codegen abaisse `new Foo()` → `lower_alloc` → `invoke_ctor` ; comme le
   ctor est `may_throw`, le poll est émis. Sans try-scope dans `make`, l'unwind propage
   `return undef` frame-par-frame. **`make` propage donc bien l'exception au niveau IR.**
2. MAIS `make` lui-même **n'est jamais inséré dans `program.may_throw`** : son corps ne
   contient ni `throw` direct, ni clause `throws`, ni `Call` vers une fonction tainted —
   seulement un `HeapAlloc` que le scanner ignore.
3. Donc au site `make()` (un `Call(Function)`), l'appelant calcule
   `skip_check = !cg.callee_may_throw(make) = true` (`expr/calls.rs:142-145`) et **n'émet
   PAS** le poll post-appel.
4. `make` a renvoyé `undef` après avoir stashé l'exception dans le thread-local ; l'appelant
   ne consulte jamais `axle_has_exception`, continue avec la valeur `undef`, et le
   `catch (e : RuntimeException)` **ne se déclenche jamais**. L'exception est silencieusement
   avalée jusqu'au prochain appel instrumenté (ou jamais).

C'est une corruption de flot de contrôle : un `catch` correct par construction ne capture
pas une exception réellement levée. Pour une `Shared<T>` levée et avalée, c'est aussi un
non-respect des invariants mémoire en aval (la valeur `undef` consommée comme un pointeur).

La gravité est S1 (sûreté/flot) : le contrat fondateur « sema décide, codegen lit » est
violé en sens inverse — codegen émet correctement le poll *intra-frame* sur la base du
`may_throw` du **ctor**, mais sema a omis de propager ce fait au **caller**, si bien que la
décision de skip côté caller lit un `may_throw` faux.

**Correction proposée (iso-sémantique vis-à-vis des programmes corrects ; durcit les
incorrects).**

Dans `BodyScanner::visit_expr` (`may_throw.rs`), traiter les variantes d'allocation
exactement comme un `Call(Constructor)` : résoudre le ctor de `a.ty` via `ctor_lookup`
(avec le même garde-fou `stdlib_handle_classes` pour le `_new` synthétique) et l'ajouter à
`self.callees`. Un seul helper, partagé par les quatre variantes :

```rust
// dans visit_expr, AVANT/APRÈS le bloc Call existant :
match &expr.kind {
    HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) | HirExprKind::SharedAlloc(a) => {
        self.record_ctor_edge(a.ty);
    }
    HirExprKind::ArenaAlloc(a) => self.record_ctor_edge(a.ty),
    _ => {}
}
```

où `record_ctor_edge(ty)` factorise la logique déjà présente dans le bras
`HirCallTarget::Constructor` (ctor trouvé → `callees.insert` ; absent + handle-class → no-op ;
absent sinon → `unresolvable = true`). Le worklist propage ensuite le taint du ctor vers
toutes les fonctions allouantes. **Aucun programme correct ne change de comportement** (un
poll en plus là où le ctor ne lève jamais est éliminé de toute façon par le `skip_check`
côté caller car le ctor non-throwing reste hors `may_throw`). Le seul changement observable
est que l'exception cesse d'être avalée.

---

### Finding 2 — `exception_check` (E0005) est aveugle au throw d'un ctor invoqué par `new Foo()` → trou dans le contrat d'exceptions checked  **[S2]** — **RÉSOLU (2026-07-04)**

> **Résolution.** `ExceptionVisitor::visit_expr` traite les quatre variantes
> d'allocation (`crates/axle_sema/src/hir_checks/exception_check.rs:112-120` :
> `HeapAlloc | StackAlloc | SharedAlloc` + `ArenaAlloc` →
> `check_ctor_throws(a.ty, expr.span)`), et la boucle de couverture est
> factorisée comme proposé : `check_ctor_throws` (`:237-244`) résout le ctor
> via `self.indices.constructors` puis délègue à `check_callee_throws`, le même
> helper que le bras `Call`. Garde-fous e2e :
> `tests/samples/compile_fail/exceptions/s08_ctor_checked_throw_via_new_unhandled.axle`
> (E0005 attendu) et
> `tests/samples/compile_pass/exceptions/s08_ctor_checked_throw_via_new_declared.axle`
> (le `!`-set déclaré couvre). F1+F2 ont bien été traités ensemble (racine
> commune). Texte d'origine conservé ci-dessous.

**Le fait.**

Le même angle mort frappe la couverture statique d'exceptions. `exception_check::ExceptionVisitor`
gère `HirCallTarget::{Function, Method, Constructor}` dans `callee_fid`
(`crates/axle_sema/src/hir_checks/exception_check.rs:225-246`), mais son `visit_expr`
n'inspecte que `HirExprKind::Call(c)` :

```rust
// exception_check.rs:95-96
fn visit_expr(&mut self, expr: &HirExpr) {
    if let HirExprKind::Call(c) = &expr.kind { … }   // les allocs ne sont jamais vues
    walk_hir_expr(self, expr);
}
```

Le module-doc affirme pourtant « Covers … and `Constructor` (a throwing constructor declares
its set with `constructor(...) ! X`) » (l. 18-19) — mais comme `new Foo()` ne produit
**jamais** `HirCallTarget::Constructor` (Finding 1), le throw d'un ctor checked passé par
`new` n'est jamais confronté au `catch_stack` ni au `!`-set de la fonction.

**Pourquoi c'est un risque.**

```axle
fn make() : Foo { return new Foo(); }   // Foo.__ctor() ! IOException  (checked)
```

`make` ne déclare pas `! IOException` et ne catch rien, mais **aucun E0005 n'est émis** :
le contrat des exceptions checked (la garantie phare du modèle strict) est silencieusement
contourné dès qu'on instancie via `new`. C'est un trou de soundness du checker, distinct du
miscompile du Finding 1 mais de la même racine. Pour le modèle strict (code user), *toute*
famille devrait être couverte ; ici elle ne l'est pas.

Le document du checker se réfère explicitement à l'invariant « name-based coverage must stay
equivalent to id-based catch » (l. 22-33) ; cet angle mort le brise asymétriquement (le
throw direct d'une stdlib exception via `new …()` dans un `try` est dispatché correctement
par codegen, mais la *vérification de couverture* manque le site `new`).

**Correction proposée (iso-sémantique pour le code déjà correct ; ferme le trou).**

Dans `ExceptionVisitor::visit_expr`, ajouter le traitement des allocs : pour
`HeapAlloc/StackAlloc/SharedAlloc/ArenaAlloc`, résoudre le ctor de `a.ty` via
`self.indices.constructors.get(&a.ty)` (déjà utilisé pour `Constructor`) et appliquer la
même boucle de couverture sur `callee.throws` que le bras `Call`. Factoriser la boucle de
couverture existante (l. 97-129) en un helper `check_callee_throws(fid, span)` appelé depuis
les deux endroits. Idéalement, **traiter F1 et F2 ensemble** car ils partagent la racine
(« un `new` est une arête d'appel vers le ctor pour l'analyse de flot d'exceptions »).

---

### Finding 3 — Double représentation de `may_throw` (`HashSet` programme + `bool` par fonction) sans lecteur réel du `bool` → canal de drift  **[S3]** — **RÉSOLU (2026-07-04, option 1)**

> **Résolution (option 1 — minimale).** Le champ `HirFunction.may_throw` est
> conservé, mais le commentaire décrit désormais l'état réel
> (`may_throw.rs:139-148`) : « The `HashSet` is the table every operational
> consumer reads (codegen's `callee_may_throw` / `call_effects`); the
> per-function `bool` feeds **only the HIR debug dump**. Both are populated
> here and nowhere else. » — l'affirmation « downstream HIR-mut passes can ask
> the function directly » (le lecteur inexistant) a disparu, et le
> single-writer est explicite. L'option 2 (suppression du champ) reste un
> nettoyage possible mais non nécessaire. Texte d'origine conservé ci-dessous.

**Le fait.**

`may_throw::compute` maintient DEUX représentations « strictement en lockstep » :

```rust
// may_throw.rs:163-166
for f in program.functions.iter_mut() {
    f.may_throw = set.contains(&f.id);     // le bool par fonction
}
program.may_throw = set;                    // le HashSet programme
```

Le commentaire (l. 156-162) justifie le `bool` par « downstream HIR-mut passes can ask the
function directly ». Or `grep '\.may_throw\b'` sur tout le workspace montre que le champ
`HirFunction.may_throw` n'est lu **que** par `pretty/hir_dump/mod.rs:197` (affichage debug).
Tous les consommateurs réels (codegen `callee_may_throw` → `may_throw_for`, `call_effects`)
lisent le `HashSet`. Le `bool` est une copie sans lecteur opérationnel.

**Pourquoi c'est un risque.**

C'est l'esprit exact de CONV-004 (« `EmitState` never mirrors a fact already stamped on the
HIR ») appliqué côté HIR : deux sources de vérité maintenues à la main. Tant qu'un seul
writer (`compute`) les écrit dans la même boucle, elles restent cohérentes ; mais le champ
invite une future passe à muter `f.may_throw` sans toucher le `HashSet` (ou inversement),
réintroduisant le canal de drift que tout le fichier cherche à fermer. Le coût actuel est
aussi un `Clone` de plus du `bool` à chaque `HirFunction::clone()` (le programme est cloné).

**Correction proposée (iso-sémantique).**

Deux options, au choix selon l'appétit :

1. **Minimal / sûr** : garder le champ (le dump debug s'en sert), mais reformuler le
   commentaire l. 156-162 pour qu'il décrive l'état réel (« le `bool` n'alimente que le dump
   HIR ; le `HashSet` est l'unique table consultée par le reste du pipeline ») — supprimer
   l'affirmation « downstream HIR-mut passes can ask the function directly » qui décrit un
   lecteur inexistant (et qui, laissée là, légitime le drift futur). CONV-031 : la doc doit
   décrire l'état présent, pas une intention.
2. **Propre** : faire lire au dump HIR `program.may_throw_for(f.id)` et supprimer le champ
   `HirFunction.may_throw` (et son écriture l. 163-165). Une seule source de vérité. À
   vérifier : aucun test ne lit le champ (les tests de `may_throw.rs` lisent `p.may_throw`,
   le HashSet — OK), et `queries.rs:72` documente déjà que la représentation « peut migrer ».

L'option 2 est la plus alignée avec la constitution ; l'option 1 est zéro-risque.

---

### Finding 4 — Fuite d'owned-locals sur l'arête d'unwind d'un `await` (poll appelé avec `call_id: None`)  **[S2]** — **RÉSOLU (2026-07-03, reconfirmé 2026-07-04)**

> **Reconfirmation 2026-07-04.** Toujours vrai sur HEAD : le `CallIdCollector`
> stampe `Await` / `AwaitTimeout` (`drop_insertion/walker_ops.rs:385-396`),
> les trois polls d'`await_op` passent `Some(node_id)`
> (`concurrency/await_op.rs:66`, `:168`, `:204`), et le sample
> `tests/samples/compile_pass/memory/owned_locals_freed_on_await_unwind.axle`
> existe.
>
> **Résolution.** La correction proposée ci-dessous a été appliquée telle quelle :
> le `CallIdCollector` de `drop_insertion` stampe désormais les nœuds `Await` /
> `AwaitTimeout` au même titre que `Call` et les allocs-ctor
> (`crates/axle_sema/src/hir_passes/drop_insertion/walker_ops.rs:385-393`), et
> `await_op` passe `Some(node_id)` au poll post-await sur ses trois sites
> (`crates/axle_codegen/src/hir_codegen/concurrency/await_op.rs:66`, `:168`, `:204`).
> Garde-fou de régression : le sample
> `tests/samples/compile_pass/memory/owned_locals_freed_on_await_unwind.axle`.
> L'arête d'unwind d'un `await` purge les owned-locals vivants exactement comme
> celle d'un `Call` may-throw. Le texte d'origine est conservé ci-dessous pour l'historique.

**Le fait.**

Le poll post-`await` passe `None` comme identifiant de site :

```rust
// crates/axle_codegen/src/hir_codegen/concurrency/await_op.rs:63 et :201
crate::hir_codegen::exceptions::emit_post_call_unwind_check(cg, None)?;
```

Dans `emit_post_call_unwind_check`, sur l'arête d'unwind **sans try-scope englobant**, les
nettoyages d'owned-locals (dec `Shared<T>`, free `T[]`, `DropOwnedObject`, `StackDtor`) ne
sont ré-émis que via `emit_call_site_unwind_cleanups(cg, call_id)` (`post_call_check.rs:122`),
qui est **un no-op si `call_id` est `None`** (l. 142-144). Le commentaire l. 116-122 énonce
précisément l'enjeu : « without re-running them every owned local in the frame leaks ».
`unwind_chain::run` ne couvre PAS ces owned-locals (il couvre defers / synchronized /
ffi-strings / arena — voir le SSOT `unwind_chain.rs:33-39`).

**Pourquoi c'est un risque.**

Un `await` peut surfacer une exception (coroutine/offload terminée exceptionnellement
re-stashée sur ce thread, ou verbe sur un handle consommé/erroné — cf. la doc l. 58-62 et le
taint `may_throw` correspondant l. 211-216). Si cet `await` est hors try-scope et que des
owned-locals sont vivants au point d'`await`, l'arête d'unwind propage `return undef` SANS
décrémenter/libérer ces locals → **fuite mémoire** (et refcount faussé pour `Shared<T>`).
Contrairement au Finding 1 c'est une fuite, pas un UAF/double-free — d'où S2 — mais c'est
une asymétrie réelle avec le chemin d'un `Call` may-throw, qui lui reçoit son `call_id` et
purge correctement.

À noter : un `await` est un `HirExprKind::Await`, pas un `Call`, donc même si on voulait
passer son `expr.id`, encore faut-il que `drop_insertion` ait stampé
`call_site_unwind_cleanups` pour ce node — ce qui n'est aujourd'hui pas le cas (le collector
cible les `Call` et les allocs-ctor, pas les `Await`).

**Correction proposée (iso-sémantique pour le chemin nominal).**

Aligner l'`await` sur le `Call` may-throw : (a) étendre le `CallIdCollector` de
`drop_insertion` (sema) pour stamper aussi les nodes `Await`/`AwaitTimeout` avec la liste des
owned-locals vivants, et (b) passer `Some(await_expr.id)` au lieu de `None` dans
`await_op.rs`. Le poll ré-émettra alors les nettoyages exactement comme pour un appel. La
correction est confinée au chemin exceptionnel (l'arête nominale continue de purger via les
statements HIR), donc aucun programme sans exception sur await ne change. *Si* l'extension de
`drop_insertion` est jugée trop large pour ce sprint de consolidation, documenter le trou
explicitement dans `.claude/roadmap/remaining.md` plutôt que de le laisser implicite — mais
la fuite est réelle et mérite au minimum un test ciblé en attendant.

---

### Finding 5 — Lacunes de tests sur le cœur du modèle d'unwind  **[S3]** — **RÉSOLU (2026-07-04)**

> **Résolution.** Les trois garde-fous proposés sont livrés :
> 1. `may_throw` : `function_allocating_throwing_ctor_is_in_set`
>    (`may_throw.rs:477-491`, avec fixtures `push_class_with_ctor` /
>    `alloc_fn`) + le pendant négatif
>    `function_allocating_nonthrowing_ctor_is_not_in_set` (`:496-506`).
> 2. `exception_check` : samples
>    `compile_fail/exceptions/s08_ctor_checked_throw_via_new_unhandled.axle`
>    et `compile_pass/exceptions/s08_ctor_checked_throw_via_new_declared.axle`.
> 3. Intégration : `compile_pass/exceptions/s08_ctor_throw_caught_by_caller.axle`
>    (le `try { make() } catch` attrape l'exception du ctor allouée via `new`).
> Le poll post-`await` est couvert par
> `compile_pass/memory/owned_locals_freed_on_await_unwind.axle` (Finding 4).
> Les tests unitaires de `exception_check.rs` (`:460-556`) restent centrés sur
> les helpers purs `is_checked` / `is_covered_chain` — la couverture du site
> `new` vit dans les samples e2e, la forme que le point 2 demandait.
> Texte d'origine conservé ci-dessous.

**Le fait.**

- `may_throw.rs` (tests l. 279-406) couvre : pure / `throws` déclaré / throw direct /
  appel d'une fonction throwing / native vide / native throwing. **Aucun test** ne couvre la
  propagation via `new Foo()` (la racine du Finding 1) — précisément le cas non géré.
- `exception_check.rs` (tests l. 342-431) ne teste que les helpers purs `is_checked` /
  `is_covered_chain`. **Aucun test** d'intégration du `visit_expr` sur un site `new` (racine
  du Finding 2).
- Le poll post-`await` avec owned-locals vivants (Finding 4) n'a pas de couverture.

**Pourquoi c'est un risque.**

CONV-032/033 : chaque unité doit couvrir le happy-path ET un cas d'erreur. Ici les trois
trous de couverture coïncident exactement avec les trois angles morts comportementaux — la
suite verte n'a donc pas pu attraper les bugs F1/F2/F4. C'est le signe classique d'un test
écrit sur la forme `Call` parce que c'est la forme facile à fabriquer en fixture, en ratant
la forme `Alloc` qui est la forme réelle du code source.

**Correction proposée.**

En complément (et comme garde-fou de régression) des corrections F1/F2 :

1. `may_throw` : un test `function_allocating_throwing_ctor_is_in_set` — programme avec une
   classe dont le ctor (`Class::__ctor`, enregistré sous `ctor_of(name)`) déclare `throws`,
   et une fonction dont le corps fait `new Class()` via `HeapAlloc` ; après `compute`,
   asserter que la fonction allouante est dans `p.may_throw`.
2. `exception_check` : un échantillon `tests/samples/compile_fail/exceptions/` —
   `fn make() : Foo { return new Foo(); }` avec `Foo.__ctor() ! IOException`, non déclaré /
   non catché → doit produire E0005. Et le pendant `compile_pass` quand `make` déclare
   `! IOException` ou enveloppe dans un `try`.
3. Un sample d'intégration `compile_pass` exerçant `try { make() } catch (e : …)` où `make`
   alloue un ctor throwing, qui *doit* attraper l'exception (échouera tant que F1 n'est pas
   corrigé — c'est le test de non-régression du miscompile).

---

## Tableau de synthèse priorisé

| # | Finding | Fichier(s) clés | Sévérité | Effort | Risque régression |
|---|---------|-----------------|----------|--------|-------------------|
| 1 | `new Foo()` ne taint pas le caller dans `may_throw` → exception avalée chez l'appelant | `hir_analyses/may_throw.rs:217-274` ; `expr/mem/allocation.rs:128-160` ; `alloc/heap.rs:239` | **S1** | faible (1 helper + 4 bras) | faible (élargit le poll, jamais le contraire) |
| 2 | E0005 aveugle au throw d'un ctor invoqué par `new` → trou exceptions checked | `hir_checks/exception_check.rs:95-96, 225-246` | **S2** | faible (même racine que F1) | modéré (peut rougir des `compile_pass` incorrects — à valider) |
| 4 | Fuite d'owned-locals sur l'unwind d'un `await` — **RÉSOLU 2026-07-03** (stamp `Await`/`AwaitTimeout` dans `walker_ops.rs:385-393` + `Some(node_id)` dans `await_op.rs:66/168/204` + sample `owned_locals_freed_on_await_unwind.axle`) | `concurrency/await_op.rs` ; `drop_insertion/walker_ops.rs` | **S2** | — | — |
| 3 | Double représentation `may_throw` (HashSet + bool) sans lecteur réel du bool | `hir_analyses/may_throw.rs:156-166` ; `program/function.rs:186` | **S3** | faible | nul (doc) à faible (suppr. champ) |
| 5 | Lacunes de tests sur la propagation via `new` + await-unwind | `may_throw.rs` tests ; `exception_check.rs` tests ; `tests/samples/exceptions/` | **S3** | moyen | nul (ajout de tests) |

**Recommandation d'ordonnancement** : traiter **F1 + F2 ensemble** (racine commune : « un
`new` est une arête d'appel ctor pour l'analyse de flot d'exceptions »), avec F5.1/F5.2/F5.3
comme garde-fous de non-régression. F4 ensuite (chemin async). F3 en nettoyage final.

**Statut 2026-07-04** : audit intégralement clos — F1 (`record_ctor_edge` +
`allocation_ctor_type`), F2 (`check_ctor_throws`), F3 (commentaire véridique,
option 1), F4 (stamps `Await`/`AwaitTimeout` + `Some(node_id)`), F5 (tests +
samples `s08_*`). Preuves sous chaque finding.
