# Bugs & correction 🐛

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Tout ce qui crashe, corrompt la mémoire ou miscompile — par sévérité décroissante.*

---

### 0.0.2. `len_source` se documentait comme optionnelle et laissait tomber la garde de bornes 🔴

La ligne portait, en toutes lettres : *« an un-run pass leaves every access on the
length lowering already stamped … a redundant header load where a constant was
available, **never a dropped guard** »*. C'est faux, et faux dans la direction
dangereuse. Non exécutée, l'accès atteint codegen sans source de longueur
utilisable et codegen n'émet **aucune** garde :

```
-O1  →  axle: index 0 out of bounds for length 0   (exit 1, correct)
-O0  →  (rien)                                     (exit 0)
```

sur `tests/samples/compile_pass/optimize/frontier/bounds_empty_array_index_zero_traps.axle`,
un sample dont le commentaire dit précisément qu'une longueur nulle n'a *aucun*
index valide. L'IR le montre sans ambiguïté : 2 `axle_panic_oob` à `-O1`, zéro à
`-O0`.

**Trouvé** en marquant les analyses auto-documentées `optional` : le différentiel
de comportement a rougi au premier passage avec deux samples, et la bissection
(remettre `len_source` obligatoire) les a réparés tous les deux.

**Corrigé** : la ligne est obligatoire et son commentaire dit maintenant
l'inverse de ce qu'il disait. Aucun `AnalysesRun` bit ne la couvrait — c'est
précisément ce qui rendait l'absence indétectable, et pourquoi « pas de bit » ne
peut pas servir d'heuristique d'optionalité. Trois autres lignes sans bit sont
obligatoires pour des raisons différentes : `buf_count`, `trait_box_synth`,
`address_taken`.

Le motif est celui que la doctrine du dépôt nomme : un commentaire qui certifie
ce que personne n'a mesuré. Il a tenu tant que rien ne pouvait couper la passe.

### 0.0.3. Réécrire la forme d'allocation après `drop_insertion` free une adresse de pile 🔴

`drop_insertion` décide si un local a besoin d'un `free` **à partir de la forme
d'allocation**. Toute passe qui réécrit cette forme après lui met les deux en
désaccord, et rien ne le recalcule : c'est le trou d'invalidation, nu.

Reproduit en déplaçant `array_idioms` du pré-check vers l'après-check, sur
`tests/samples/compile_pass/arrays/memset_inclusive_range.axle` (sortie 127) :

```llvm
%arr = alloca [10 x i32], align 4          ; alloc_routing → pile
call void @llvm.memset...(ptr %arr, i8 0, i64 40, i1 false)
call void @free(ptr %arr)                  ; drop_insertion → tas
```

Le memset est correct (40 octets, les 10 éléments). C'est le `free` sur une
adresse de pile qui tue le programme.

**Ce que ça révèle sur le modèle de tiers.** La position de ces passes est
obligatoire alors que les passes elles-mêmes sont supprimables — deux questions
que `PassTier` confondait. Les lignes du pré-check portent donc `Lower` (« peut
précéder un vérificateur ») tout en restant `Optimise` dans le vocabulaire
(`Transform::tier`), et `-O0` les coupe toutes. La divergence est documentée au
`//!` de `transforms_schedule.rs` ; elle disparaît quand une passe pourra
déclarer qu'elle invalide la décision de drop.

**Correctif posé — détection, pas réparation.** `Inv` vaut désormais
`hir_shared::facts::FactSet`, et le fait `SemaFact::DropPlan` porte précisément
ce qui a ranci : « les nettoyages de fin de portée correspondent aux allocations
pour lesquelles ils ont été choisis ». `drop_insertion` le publie via son
`on_ran` ; les trois lignes qui déplacent le stockage d'un binding
(`escape_promote`, `ctor_inline`, `array_idioms`) le déclarent détruit ; le
driver applique. Le bit finit faux si l'une d'elles tourne après le producteur,
et `assert_analyses_ran` le nomme.

Vérifié en rejouant l'arrangement : `array_idioms` déplacé après les checks
donne maintenant

```
the drop plan was invalidated after drop_insertion drew it and nothing
recomputed it — a pass that rewrites where a binding's storage lives must
run before the plan is drawn, not after
```

au lieu d'un `free` sur une adresse de pile. Le mécanisme ne **répare** pas : il
efface le bit, personne ne relance la passe. Effacer avant le producteur ne coûte
rien (il repose le bit), effacer après est le défaut — d'où le sens de la
détection. Conséquence à connaître : la direction de conservativité s'inverse par
rapport au `Changed` du kernel, sur-déclarer n'est plus gratuit mais devient un
faux rapport. C'est écrit au `//!` de `hir_shared/facts.rs`.

**`const_fold` est armé aussi.** Il peut figer un compte de `malloc`
(`malloc<T>(2*4)` → `8`) ou une valeur de remplissage, ce qu'`alloc_routing` lit
via `const_count` / `byte_replicable_fill_byte` pour choisir la tier — pile
comprise, qui n'a *aucun* free. Même famille de danger, exposée par l'instance
post-check qu'`inline_trivial` alimente.

Il déclare donc `DropPlan`, sur un verdict étroit : `fold_program` répond
`Changed::Yes` **uniquement** quand un pli a rendu constant le `count` ou la
valeur d'une allocation (transition `None → Some` sur `as_int_literal`, relevée
de part et d'autre du walk des enfants). Tout autre pli n'arme rien, et le
déclarer aurait vidé le bit à chaque compilation — le faux rapport qui éteint un
garde.

Mesuré : sur les ~1350 samples du corpus, l'instance post-check ne gèle jamais un
compte d'allocation. Le danger est réel en principe, absent en pratique
aujourd'hui, et détecté le jour où il apparaît. Les trois verdicts sont épinglés
(`test_folding_an_allocation_count_reports_changed`,
`test_an_already_constant_count_reports_unchanged`,
`test_folding_ordinary_arithmetic_reports_unchanged`) — sans le second, un
tableau de taille fixe suffirait à vider le bit sur presque tout programme.

Même famille que §0.0.4 : une passe obligatoire lit ce qu'une passe optionnelle
a produit. Les deux ont été trouvées par le même garde,
`opt_floor_equivalence`.

### 0.0.4. `drop_insertion` n'émet rien pour un local de classe resté sur le tas 🔴

Un `let g : Guard = new Guard(...)` dont l'allocation **n'a pas** été promue sur
la pile ne reçoit ni son appel de destructeur ni son `free` : le `drop()` de
l'utilisateur ne tire jamais, en silence, et l'objet fuit. Le diff HIR fait deux
lignes, sur `tests/samples/compile_pass/memory/drop_user_destructor.axle` :

```
avec escape_promote     let g = stack Guard(...)  +  stack_dtor[class#19](local#2)
sans escape_promote     let g = new Guard(...)    +  (rien)
```

Le sample sort `1` (« missing drop ») au lieu de `0`. Dix samples frères
(refcount / teardown de `ArrayList` / `HashMap` / `HashSet` partagés,
`base_dtor_runs_for_subclass`, l'unwind `l3d_unwind_cleanup_releases_owned_local`)
échouent de la même façon.

**Invisible jusqu'ici** parce que `escape::promote_stack_allocations` tourne
toujours et promeut ce cas : le chemin tas n'était atteignable que par l'outillage
interne (`disabled_transforms`, exposé au seul `axle_mcp`). Le nouveau plancher
`-O0` l'aurait rendu atteignable en ligne de commande.

**Une moitié corrigée : la dépendance est explicite.** `drop_insertion` lisait la
*forme* du nœud (`is_async` était la seule cause connue de non-couverture).
Il lit maintenant la propriété — `Walker::escape_unproven`, calculé depuis
`analyses_run.escape_promotion` que la ligne d'`escape_promote` publie par son
`on_ran`. Deux tests unitaires épinglent les deux lectures ; ni l'une ni l'autre
seule ne distingue « lit le fait » de « enregistre toujours ».

**L'autre moitié ne se corrige pas ainsi — mesuré.** Enregistrer un nettoyage pour
tout `HeapAlloc` survivant quand la promotion n'a pas tourné double-free **onze**
samples : `spawn_nested_class_field`, les trois `arena_*`, les alias
inter-itération (`for_of_outer_local_alias_cross_iteration`),
`arraylist_class_elements_distinct`, `stack_dtor_realias_no_double_free`,
`promote_object_into_spawn_stays_heap`. Ce sont des allocations qui s'échappent
réellement, par des chemins que les skips `moved_out` / `explicit_freed` ne
couvrent pas.

Donc **aucune des deux lectures n'est disponible** : l'absence de promotion ne
veut dire ni « échappée » (fuite, §0.0.4) ni « non échappée » (double-free, les
onze). La raison est que le fait n'est pas sur le programme — la marche d'escape
le calcule et le promoteur le consomme.

**Le correctif réel** est de scinder la passe : une **analyse obligatoire** qui
estampille quelles allocations s'échappent, et une **promotion optionnelle** qui
réécrit les autres. `drop_insertion` lit alors l'estampille au lieu de la forme
du nœud, et `escape_promote` devient honnêtement `Optimise`. C'est un refactor de
`hir_passes::escape` (collector / promoter / arena), pas une retouche.

**Le chemin outillage est fermé.** Tant que les deux lectures sont fausses, la
configuration sans promotion n'est pas une configuration : `Transform::is_mandatory`
(dérivé de `tier()`) la fait refuser aux deux frontières qui acceptent un « tourne
sans X » — `TransformsToggle::try_disable` côté typé, `axle_matrix` côté texte —
et `drop_insertion::run` refuse un programme qui l'atteindrait quand même, plutôt
que de choisir en silence l'un des deux torts. `assert_analyses_ran` tient le bit
en conséquence. Le refus est prouvé rouge sans le garde
(`transform_independence::test_disabling_a_mandatory_transform_is_refused`).

En attendant, `EscapePromote` et `CtorInline` restent `Lower` avec ce raisonnement
écrit au verdict. Le garde qui a tout mesuré :
`crates/6-tools/axle_cli/tests/integration/opt_floor_equivalence.rs` — 950 samples
compilés et exécutés aux deux niveaux. Reclasser sans scinder rougit ce test dans
les deux sens : treize samples si le chemin tas fuit, onze s'il double-free.

### 0.0.5. `free(obj.champ)` hors de `drop()` libère deux fois 🔴

```axle
class Box { data : i64[]; }
fn main() : i32 {
    let bx = new Box();
    bx.data = malloc<i64>(4);
    free(bx.data);     // EXIT=127, de -O0 à -O3
    return 0;
}
```

`free_stmt` (`hir_passes/drop_insertion/handle_stmt.rs`) épluche sa cible avec
`peel_to_local`, qui rend `None` pour un accès de champ : le `Free` est émis tel
quel, et `ExplicitFreeCollector` — qui n'accepte qu'un `Local` nu — ne désamorce
donc pas la destruction synthétisée de `Box`. L'IR porte deux
`__axle_runtime_huge_free` sur la même base.

Trois graphies partagent la panne, et une seule est sûre : `free(bx.data)`
depuis l'extérieur et `fn release(self) { free(self.data); }` libèrent deux
fois ; `drop() { free(self.data); }` est correctement supprimé. C'est
l'orthographe, pas la propriété, qui décide — exactement le mode de dérive que
la doctrine nomme (« dérive un fait de la propriété, jamais de la graphie »).

**Antérieur au retypage de `malloc<T>(n)`** : vérifié `EXIT=127` au commit de
base pour `i64` comme pour `i8`. Le passage au type tableau n'a pas créé la
panne, il l'a généralisée — la forme `i8`-only était la seule à passer avant.

Deux issues cohérentes : faire éplucher à `free_stmt` une lvalue de champ et
désenregistrer la destruction synthétisée de ce champ, ou rejeter le `free` avec
un diagnostic qui nomme `drop()`. La seconde est symétrique de E0514 (libérer ce
qu'on ne possède pas) et se garde de la même façon.

---

### 0.0.6. Un `use` non enraciné en `std` n'est vérifié par personne 🟠

E0756 ne teste que les chemins dont la racine est `std`
(`preregister_ids.rs::stdlib_path_holds`). Tout le reste traverse sema sans un
mot et casse au build sur une erreur interne :

```
$ axle check t.axle          # use totally::bogus::notAThing;
✓ Check successful
$ axle build t.axle
error[CODEGEN]: Unsupported feature: call target not yet implemented: Discriminant(7)
```

Même chose pour un `use crate::utils::helper;` mal orthographié — et
`use crate::…` est la graphie ordinaire dans `tests/programs/` et dans la doc
publique des projets. Le commentaire de `stdlib_path_holds` affirme qu'« un
module local est vérifié par le résolveur de projet » : rien ne le fait. Tant que
ce n'est pas vrai, cette phrase doit disparaître — une justification qui nomme un
mécanisme inexistant est pire que pas de justification.

---

### 0.0.7. `resolve_import` calcule le bon module et le jette 🟠

`std/io` déclare `trait InputStream`, `std/net` déclare `class InputStream`.
`use std::io::InputStream;` franchit E0756 — le symbole existe bien sous le
chemin écrit — puis `register_import_binding` lie **celui de `net`**, parce que
la liaison est indexée sur le seul nom de la feuille. Le programme échoue plus
loin sur `[E0006] Wrong number of arguments`, en désignant une ligne correcte.

Le chemin est désormais validé et reste jeté avant de pouvoir sélectionner.
Correctif : passer le `Some(module_path)` de `resolve_import` à
`register_import_binding` et indexer la liaison sur `(module, nom)`. Précédent
pour la version courte : `enum_module_count` rejette déjà cette ambiguïté pour
les enums.

---

### 0.0.8. Un builtin de prélude nu masque une fonction utilisateur du même nom 🟠

```axle
fn println(x : i32) { print("USER:"); print(x); print("
"); }
fn main() : i32 { println(7); return 0; }   // affiche `7` — le corps utilisateur est mort
```

`resolve_callable` (`hir_builder/ctx/callable.rs`) interroge
`bare_callable_builtin` **avant** `lookup_function`. Les méthodes de classe, les
locales et les `use` du même nom ne sont pas touchés : seul le cas de la
fonction de haut niveau capture. Deux issues : ordonner `lookup_function`
d'abord, ou rejeter la déclaration en collision avec un diagnostic. Le silence
est la seule option à écarter.

---

### 0.0.9. Un builtin `void` se lie à une locale typée 🟠

`let n : i32 = println("x");` construit — `n` reçoit le placeholder unit — et
`let s : string = println();` s'échappe en erreur interne de codegen
(`axle_printf_s already declared as "i32 (ptr, i8)"`). Deux défauts empilés :
sema accepte `Unit → string`, et la panne qui remonte est interne. Correctif :
typer `HirType::Unit` un appel de builtin à `ret: None`, et laisser
l'assignabilité le rejeter avec le message qui existe déjà.

---

### 0.0. Kernel L0 / `hir_shared` — résidus ouverts

Ce qui survit de la refonte « mécanique générique en couche L0 » :

- **Async mid-suspend cancel leaks a heap-owned frame field** 🟡 — `axle_future_cancel`
  (`teardown_coro_frame`) frees only `string` frame fields; an owned object /
  `Shared<T>` / `T[]` still live at cancel leaks. Needs generalised codegen
  (`coro_create.rs` + `teardown_coro_frame`).

- **Mécanismes gardés hand-rollés — décidé, ne pas rouvrir.**
  - `IdTable` / `ModuleCg` → `FrozenMap` : `naming.ids` est un **champ stocké**
    threadé par référence (41 sites d'insert). Le type-state consume-on-freeze
    exige un transfert de propriété — impossible sur un champ de type fixe sans
    (a) enum runtime (zéro gain compile-time) ou (b) threader deux types dans
    tout le pipeline. L'`assert!` runtime couvre le cas-bord, et les lecteurs
    `&IdTable` ne peuvent déjà pas muter.
  - `dataflow` générique pour `subclass_closure` : la passe a un **contrat
    d'ordre de déclaration** strict dont dépend l'IR de dispatch d'exception,
    que le `HashSet` de `propagate` casserait (= miscompile). Idem pour les deux
    point-fixes d'escape, leak-critical. Hand-rollés corrects gardés.
  - `orchestrate` → `pass::Schedule` : `run_recovering` n'est pas une liste de
    passes uniforme (bookkeeping interleavé, deux gates) ; les listes internes
    uniformes (`checks_schedule` / `transforms_schedule`) sont déjà sur
    `Schedule`, l'orchestrateur externe est impératif à dessein.

- **Adoptions déférées** (iso-sémantiques quand faites, gain faible) :
  `LocalMinter` (drop_insertion / materialize_temps détachés) ;
  `snapshot_then_stamp` (6 analyses, garantie d'emprunt) ; le seed / write-back
  de `LowerCtx` (emprunt + double compteur) ; `stamp_each_function` ; le
  collecteur owned-string-decl near-dup (leak-critical) ; côté codegen,
  `thunk_counter` → `IdAllocator`.

- **Fuite ownership des collections — reste : généralisation owned-class** 🟠 —
  séparée du §2. Le teardown des éléments `string` possédés d'une collection
  (`HashMap<string,…>` / `HashSet<string>` / `ArrayList<string>`, mesuré ~64
  o/itér avant fermeture) est en place : leaf `ArrayElementCleanup::FreeString`
  (release per-slot, no-op sur un littéral via `STRING_STATIC_LEN_TAG`,
  `runtime/src/marshal.rs`), stamp d'instance `HirProgram::owned_string_array_fields`
  (backing `T[]` monomorphisé en `string[]`, jamais un `string[]` utilisateur)
  lu par `synth_dtor`, et nœud `HirStmtKind::ReclaimSlot { place, cleanup }`
  inséré avant chaque store d'écrasement (put-overwrite / réutilisation de
  tombstone `remove`) par `element_ownership::insert_reclaim_and_mark_moves`
  sous le gate public-mutator (jamais un helper rehash/grow). Le même mécanisme
  ferme la fuite `Shared<U>` overwrite-without-move (disposition `RefcountDec`
  sur l'élément déplacé) et stampe le paramètre move-in `ContainerMove::Consumes`
  → use-after-move rejeté `E0501`. Contrat CONV-001 tenu (disposition stampée
  par sema, transcrite par `hir_codegen::mem::reclaim_slot`).

  **Reste ouvert** 🟡 — généralisation à l'élément owned-class (`HeapOwned<U>[]`).
  `ArrayElementCleanup::classify` / `DtorThenFree` sont déjà génériques, mais un
  backing field owned-class n'est ni stampé (pas d'équivalent
  `owned_string_array_fields`) ni consommé : `store_disposition` classe
  `HeapOwned<User(_)>` en consume-only **sans reclaim** (une classe sans dtor n'a
  rien à libérer per-slot ; un `free` non-apparié corromprait). Fermer ça = un
  stamp de backing owned-class + consommation `synth_dtor`
  (`DtorThenFree`/`free`) + retrait du gate d'instance. Ce dernier rend le
  double-free d'alias non-représentable et exige une validation drop-counter sur
  arbre propre — même machinerie déférée (`field_reclaim` / `synth_dtor` /
  codegen `array_free`) que le résidu rehash-before-grow du §2(a) : les deux
  ferment ensemble ou pas du tout.

### 0.05. Sprint-11 bug residuals — fix pass (état)

Second fix pass over the 12 `.claude/audit/bugs/` reports. The
safe, bounded residuals were closed; a few remain deferred with a reason.


**Différé (avec raison, chemin scopé)** :
- **Stdlib metadata F1** : fix complet = `generic_body: Option<HirFunction>` → struct
  export shallow (retire le canal de drift ; le canary n'est que partiel). Massif (miroir
  de tout l'arbre HIR).
- **GENERICS B2-B5** (noisy-fail `body_remap`) : chemin user-facing, dépend de la complétude
  de la map d'ids (invariant subtil, non-local) ; durcissement erroné casserait des collections
  user hors corpus. Après analyse dédiée, pas en balayage. B6 : non-bug (clé `Debug` injective).


**Confirmés blocked / disproportionnés (investigués finement, non fixés)** :
- **VECTOR shuffle-via-variable** + **PATTERN N2 (const-bool)** : les deux exigent de
  const-évaluer une valeur (init de variable / valeur du const) **au site du check dans
  `hir_builder`**, or `const_fold` tourne *après* (hir_passes) → infra absente à ce point.
  Edge cases (over-reject rare / latent codegen). `ConstEq` porte une *référence* au const,
  pas sa valeur.
- **GENERICS B6 (clé cache = `Debug`)** : non-bug (le `Debug` dérivé est injectif
  aujourd'hui). Fix « clé structurelle » = cascade `Eq`+`Hash` sur `HirType` et tout ce
  qu'il contient (`FunctionSig`/`ArraySize`/…), OU clé-hash à **risque de collision** (pire).
  Disproportionné pour un smell. B1-B5 (noisy-fail) : latent-inatteignable + load-bearing.
- **VISITOR choke-points** : même le walker le plus simple (`break_continue`) a une
  sémantique **par-variant nuancée** (un `ForLoop` visite init/cond/update à profondeur
  *externe*, le corps à profondeur *interne*) — un classifieur `is_loop()` uniforme
  **changerait le comportement**. Refactor par-walker à haut risque (sûreté mémoire),
  pas un swap mécanique. Latent (aucun trou déclenchable).
- **CROSS F1** : « struct export shallow » pour `generic_body` = mirroir figé de **tout
  l'arbre HIR** (body = `HirBlock`/`HirStmt`/`HirExpr`), énorme. Le canary `size_of` reste
  la garde pragmatique. F8 : intentionnel (miroir du lowering sema).
- **RUNTIME S3-1** : voir ci-dessus (fix 4 couches + bump schéma pour une fuite bornée).

### 0.06. Sprint-11 perf review — latent soundness hazards (deferred)

Sound today but load-bearing on an external invariant, not on the analysis
itself — none reachable at the current language surface, each deferred with a
fix sketch (🟡).

- **`termination` assumes a body-less leaf returns.** The callee gate seeds
  its fixpoint with every body-less `extern "C"` declaration and treats
  `Builtin` /
  `VectorBuiltin` intrinsics as returning. Load-bearing on an external
  invariant: no shipped `axle_runtime` / `axle_stdlib` native spins forever
  without carrying `noreturn`. Denying them instead is sound but forfeits
  `willreturn` on anything that transitively reaches `Console::println` —
  i.e. every real program — so the assumption is deliberate. Revisit if a
  blocking/diverging native ever lands without `noreturn`.
- **Sound mono-thread mutex elision** (`concurrency/mutex.rs`). A first cut
  keyed `axle_mutex_lock`/`_unlock` elision on a global `threads_spawned()`
  snapshot; it was reverted as an S1 — the snapshot is falsifiable by a
  `spawn` *inside* the held `synchronized` block, which flips the flag
  mid-critical-section, so a peer thread joining on the same key finds no
  registered entry and "acquires" a fresh uncontended mutex (lost updates,
  broken mutual exclusion). The lock now always registers a real per-key
  entry. A sound elision must key on genuine *per-lock* contention (was this
  specific key ever contended?), not a process-wide has-any-thread-spawned
  snapshot — deferred until that contention signal exists. The registry
  sharding that landed alongside it (`[Mutex<HashMap>; MUTEX_SHARD_COUNT]`)
  is sound and kept.
- **Reactor unit-test isolation** (`concurrency/coro/mod.rs`). The IO-reactor
  unit tests (`test_io_pollable_completes_through_the_loop`, …) share the
  process-global task table and run in parallel under `cargo test`, so a
  concurrent test's `advance_io_round` can poll another's registered pollable —
  a low-probability flake surfaced once under full-workspace load (product path
  sound: the reactor sample runs stably, no starvation). Fix: serialize the
  reactor unit tests (a shared test mutex / `#[serial]`) or reset the global
  table per test. Test-only; not a runtime hazard.

### 0.1. Sprint-08 drop/refcount — end-to-end sample proof (deferred)

The sprint-08 `hir_passes` audits (refcount_balance / drop_insertion /
loop_misc / inline_trivial) are landed and unit-tested (git log). The only
open tail is an end-to-end `compile_pass` proof of the `FreeArray`
declaration-alias single-free (`let b = make(); let a = b;`) and the weak
alias single weak-dec (`let w2 = w1;`). La forme de surface existe
désormais : `malloc<T>(n)` est un `T[]`, donc une fonction qui renvoie un
tableau dynamique s'écrit et se passe comme n'importe quelle valeur. Reste
à écrire les deux samples.

### 0. ACTIVE WORKLIST — UAF / leak teardown blockers

What survives of the L-2…L-5 teardown chantier (B1/B2/B3 = L-4/L-5
landed; closed items live in `git log`). Every step's merge gate is
the anti-double-free tripwires (`cargo test -p axle_cli --test
integration` compiles+runs the whole corpus; a double-free shows as
exit `None`/SIGSEGV).

**B4 — Handle-class drop (L-2, e.g. HashMap) — RISKIEST, do last.** A
handle is an `i64` (`HirType::User(id)`, `id ∈ stdlib_handle_classes`);
`let m2 = m` copies the i64 → aliasing, naive per-local delete
double-frees. AND no `__dtor`/`_delete` is synthesised for handle
classes today. Needs a single-owner analysis for `i64` handle locals
(move semantics or an origin map) + a registered teardown shim. The
B2 alias machinery (DropArray skip set) is the model.

**B4-fix — valider la garde du handle déplacé dans un callee async.**
`collect_moved_out` lit désormais l'`retains_arg_async` async-aware : un callee
**async** capture le handle par valeur dans sa frame coroutine, et le teardown
de frame ne libère que les champs `string` — sans ça, le `CloseStdlibHandle` de
fin de portée (B4) émet un close de repli qui court contre le `peer.close()` du
handler (double-free / SIGSEGV, vu sur `tests/http_server`). ⚠️ La garde
`tests/samples/compile_pass/concurrency/async_socket_moved_into_handler.axle`
est écrite mais **jamais exécutée** : vérifier qu'elle rougit sans le fix et
passe avec (`cargo test -p axle_cli --test integration`) avant de clore. Doc :
[`sema/transforms/async-lowering.md`](../docs/sema/transforms/async-lowering.md)
§"Why this position".

**B-S2 open increments** (leak-only, never double-free; the core +
ctor-throw cases are landed — see
[`memory/runtime/destructors.md`](../docs/memory/runtime/destructors.md)
§"Owned-local cleanup on a propagated exception"):
- (ii) propagation to an enclosing `try` in the *same* frame (codegen's
  case-A path drains only synchronized cleanups);
- (iii) a throwing call buried in a block-expression (stamped with the
  outer scope, missing the inner-block locals).

---

### 2. Open runtime bugs

- 🟡 **Un diagnostic multi-fichiers nomme le bon crate et la bonne ligne de
  code, mais son *numéro* de ligne compte depuis le texte mergé.**
  `axle_project::merge` concatène les fichiers d'un crate en une seule chaîne,
  donc un `SourceId` couvre un crate entier et la numérotation part du haut du
  merge (marqueur `// ==== module: … ====` par fichier). Le rendu par
  `SourceId` est en place (`axle_cli::errors::SourceIndex`) ; ce qui manque est
  la numérotation par fichier, qui exige le modèle par-fichier que
  `axle_project::unit` construit déjà pour la LSP. Vivait dans
  [`optimisations.md`](optimisations.md), où ce n'est pas une optimisation.

- 🟡 **`tests/http_server/README.md` §"What the numbers show" is stale — it
  describes a gap that measurement no longer finds.** It claims Axle is
  "~2–3× slower at `ITERS=200k`" (the regime where the fixed per-request async
  cost dominates) and "within ~1.3×" at `ITERS=1.5M`, then builds a perf
  agenda on that gap: coroutine frame allocation, event-loop round-trips, and
  a fresh reply-body `AxleString` per request, concluding "beating C here
  means a reusable / stack reply buffer". A run on this box (Windows,
  `windows.sh`, `-O3`, all three servers byte-identical, 0 errors) puts Axle
  at parity in **both** regimes: `ITERS=1.5M` → 819.6 rps vs C 814.9 / Rust
  825.1; `ITERS=200k COUNT=10000` → 4196.0 rps vs C 4269.0 / Rust 4254.8
  (1.7% off C, not 2–3×). Presumably the eager-fast-path / `repeat`-in-place /
  `writeAsync`-from-string-bytes work already landed the win the section is
  still asking for. **Partial:** the README body no longer prints invented
  figures (it points to running `linux.sh`/`windows.sh` + this §2), and a
  banner now heads the section flagging that the "remaining gap" agenda (stack
  reply buffer, pooled coroutine frame) is a hypothesis contradicted by the
  single Windows parity run and pending a Linux re-measure — no Linux figures
  were invented (this session cannot run benches). Still needs a Linux
  re-measure before the agenda paragraphs are rewritten or dropped.

Surface bugs surfaced by the stdlib compile_pass coverage sweep
that still need investigation or are dependent on bigger fixes:

Bugs surfaced by the public-book snippet-compilation sweep (each
reproduced with a minimal program through `axle build` + run):

- **`axle-lsp` ne vérifie pas la fraîcheur du stdlib embarqué.** Le CLI
  (`stdlib_guard::ensure_fresh_stdlib`) et `axle-mcp` (`tools/health.rs`)
  comparent le stamp content-addressed `STDLIB_SOURCE_FINGERPRINT` à l'arbre
  au démarrage ; `axle-lsp` embarque le même blob sans appeler
  `source_drift()`, donc lui seul peut encore servir des contrats `throws`
  périmés en silence. Reste : l'y router.
- **Payload d'enum `Shared` aliasé en position value-block imbriquée.** Un
  `EnumCtor` dont le payload `Shared` est **aliasé** et qui est construit dans
  une position value-block que `rewrite_value_blocks` n'atteint pas
  (`let c = { ...; V(s) }`) peut manquer son `RefcountInc` de co-ownership →
  risque de double-free. Les positions réalistes (init directe, retour, assign,
  branches `?:`/`match`) sont toutes couvertes, et un payload `Shared` **frais**
  (le cas courant) n'a jamais besoin d'inc.
- **Owning collections (`Shared<U>` elements) — one leak, one fragile signal.**
  `ArrayList`/`HashMap`/`HashSet<Shared<U>>` add/get/iterate/grow/rehash/set/
  removeAt are sound (`instantiate::element_ownership` inc + destructor dec,
  drop-counter samples).

  (a) **The surviving leak is on the abandoned buffer**, not on an
  overwrite. `clear` (meta reset) and `remove` (tombstone) leave the element
  *unreachable but still live* in the backing buffer; it is released only by the
  destructor's full-capacity sweep. When a `__rehashInto` / `__growTo`
  intervenes first, it copies only the **live** entries and frees the old buffer
  **bare** (moved-from classification) — those elements are dropped on the
  floor. Measured with drop-counter repros on a clean tree
  (`HashMap<i32, Shared<Guard>>`, one shared drop cell):
  clear-only → 10/10 (no leak, the sweep catches them);
  clear + forced grow → **48/50** (2 leaked); remove ×10 + forced grow →
  **43/50** (7 leaked).

  **Not fixable from `.axle`** — measured, not assumed. Binding each dead slot
  to a local in `__rehashInto` (`let deadVal : V = oldVals[i];`, intending the
  local's scope-exit dec to release it) changed nothing (48/43 unchanged): a
  carried body bypasses `refcount_balance`, and `element_ownership` only stamps
  **param stores**, so an `Index`-read local gets no dec. Closing it needs the
  deferred sema work — a per-element dec on the abandoned buffer plus a null-out
  of the moved-out slots (so the sweep's null-skip makes the two halves
  disjoint) — i.e. the same "retrait du gate d'instance" machinery
  (`field_reclaim` / `synth_dtor` / codegen `array_free`) already parked above.

  (b) **`internal_helper_fids` reachability signal — unreachable today, PROVEN,
  but the reachability half is already wrong.** The signal marks any method
  called from a sibling. Enumerated at HEAD: HashMap/HashSet → {`__rehashInto`,
  `__insertRaw`}; ArrayList → {`__growTo`, `indexOf`, `sort()`,
  `sortDescending`, `__introsortDescending`, `__floorLog2`, `__introsort`,
  `__reverseRange`, `__swap`, `__heapSort`, `__partition`, `__insertionSort`,
  `__siftDown`, `__radixSort`}. That set already contains **three public API
  methods** — `sort()` and `sortDescending()` (reached from the `sort(dir : Sort)`
  overload) and `indexOf` (reached from `contains`).

  The signal is thus *necessary but imprecise*. Necessary: without it
  `__insertRaw` would be inc'd and over-count on every rehash (a leak).
  Imprecise: those three public methods are misclassified, and it costs nothing
  only because the **per-store filter** absorbs it — none of them param-stores an
  element, so there is no inc to strip. Proof that no method satisfies both "in
  the internal set" and "param-stores a *fresh* element": `__insertRaw` is the only member
  that both takes an element param and param-stores it, and its sole caller
  `__rehashInto` passes `oldKeys[i]` / `oldVals[i]` — `Index` reads, i.e. moves.
  Every other member either takes no element param (the sort family, `__growTo`;
  `__swap` takes indices, and its stores read an `Index`/local, not a `Param`)
  or only reads it (`indexOf`). `__insertionSort`'s `self.data[j+1] = key`
  stores a *local*, not a `Param`, so it is correctly not inc'd. `ArrayList.set`
  reaches its slot through `setUnchecked`, which lowers to the **same**
  `Assign` → `HirLValue::Index` node (only `check` differs), so it does keep its
  inc.

  The margin is one natural method wide: an `addAll` / `putAll` / copy-ctor
  calling `self.put(…)` puts `put` in the internal set, stripping its inc **and**
  its reclaim on *every* call — including direct user calls — - i.e. a
  double-free. The origin-based fix is interprocedural (a param is moved-in iff
  every intra-class call site passes a backing-store `Index` read) and needs one
  fact more than origin: whether the source buffer is being *abandoned*, since
  `addAll` reading a live foreign container must **not** dec its source. That
  lands in `field_reclaim` / `drop_insertion` — the same deferred machinery as
  (a)'s residue, so the two close together or not at all.
- **`std/io` async streams segfault at runtime.** `FileInputStream.readAsync`
  / `FileOutputStream.writeAsync` (instance `extern "C" fn` returning `Future<…>`
  via the `Offload` worker, mirroring `Socket.readAsync`) compile + link but
  SIGSEGV when run. The net async path works, so the suspect is marshalling an
  `i8[]` buffer argument to an instance `extern "C" fn` on a handle class (net
  passes scalars/strings, not arrays). The architecture is settled — async on
  the concrete file streams, never on `File` — and the native shims live in
  `git log` (removed from `native/io/` until the runtime path is fixed). The
  `.axle` methods are withheld so no segfaulting API ships.
- **Trait-typed fields — class-implementer case gated with E0709; boxed-value
  field works; full owning lowering specced.** A field like
  `source : own InputStream` parses (commit 98b9f37c) but the ownership
  qualifier is dropped in lowering (`type_def::lower_field` reads neither
  `own` nor `shared` — the parser collapses both onto a `StructField.is_shared`
  bool sema never consults). The field *storage* lowers to a **guarded** opaque
  pointer (`decl_types` / `types.rs` route `User(trait)` through
  `trait_type_ids`), so the historical "SIGSEGVs codegen" claim appears **stale
  post-guard-seeding**: a **boxed value** field (primitive / `struct` / `enum`
  coerced into the trait, §5.11.5) demonstrably compiles + runs, memory-safe,
  conservatively leaked — `compile_pass/oop/primitive_to_trait_value_escaping.axle`
  stores a boxed `i32` into `Holder.item : D`. The genuine open defect is the
  **class-implementer** field: a class object stored in a trait field leaks
  (its `own`/`shared` qualifier dropped → never freed / never refcounted).
  ⚠️ Whether the class path also *still segfaults* (vs. leaks only) is
  **unverified this pass** (no build); a class→trait-field repro
  (`class C : Trait; class W { f : Trait; ctor(own c : Trait){ self.f = c; }
  fn m(self){ return self.f.method(); } }`, drop-counter / exit-code) should
  settle it — @debugger.
  **Landed (this pass — needs `cargo build -p axle_sema` + corpus verification,
  I could not build):** `hir_checks::trait_field_gate` rejects a trait field
  whose trait has a genuine **non-box class implementer** with **E0709**,
  telling a real implementer from a §5.11.5 box via `trait_box_rows.box_class`
  (a `(trait, class)` `trait_dispatch_rows` key whose class is not a box). Run in
  `run_value_trait_check` alongside E0605, gated off LSP/stdlib. Partition:
  zero-implementor field → E0605, class-implementer field → E0709,
  boxed-only-value field → **allowed** (so the escaping sample stays green —
  the load-bearing regression guard for the box-exclusion predicate). Sample
  `compile_fail/oop/trait_typed_field.axle` (E0709). New code: `error/code.rs`
  E0709, `error/msg/unsupported.rs` factory, `hir_checks/trait_field_gate.rs`,
  wired in `hir_checks/mod.rs` + `pipeline/orchestrate.rs`. *A trait field that
  silently drops a class's ownership can no longer ship past sema.*
  **Specced (the rest — @architect / @dev, needs build verification):** the
  bounded owned/borrow-field slice that unblocks `BufferedInputStream` —
  (1) AST/parser: carry a 3-way ownership on the field (`own` vs plain-borrow
  vs `shared`); today the parser loses the `own`-vs-borrow distinction (both →
  `is_shared=false`); (2) sema `lower_field`: wrap the field type by tier
  (`own`→`HeapOwned(User(trait))`, `shared`→`HeapShared(...)`,
  plain→`Borrow(...)`), so the existing pointer-field / refcount / drop
  machinery transcribes it; (3) hook `calls::trait_box::try_box_coercion` at
  the field-store site (`expr/assignment/mod.rs::assign`, between the rhs
  lowering and `check_assignable`, mirroring `var_decl.rs`); (4) `own`-field
  single-free needs the deferred **owned-trait representation** (freeing a
  `HeapOwned(User(trait))` field requires an RTTI-dispatched destructor — the
  same gap §5.11.5 defers), so the borrow-view slice (leak-accepted, memory-
  safe) lands first and the owning slice follows the owned-trait rep.
  Meanwhile `std/io` keeps its file-only text wrappers (`BufferedReader` /
  `BufferedWriter` / `PrintWriter` over a `FileInputStream` /
  `FileOutputStream`, handle-steal) as the stopgap.
- **Enum modernization — remaining blockers.** The `enum as <int>` cast +
  facade pattern (shipped for `LogLevel`) modernizes a native-fn module
  cleanly, but two cases are still blocked:
  - **Enum-typed builder method on a native handle class** (e.g.
    `HttpRequest.setMethod(HttpMethod)`). The *synthesis-side* discriminator is
    fixed: `stdlib_class::synthesize` keys "regular heap vs native i64 handle"
    on the class's **native instance surface**
    (`declares_native_instance_method` — any `extern "C" fn m(self, …)`), which is
    the handle receiver ABI itself and is stable under adding a façade. The
    same change corrects three standing misclassifications: `Process` (native
    handle, read as regular because of its two `static fn` delegates — the bug
    already live), `Pair` and `DefaultRankable` (read as handles, binding a
    `_new` symbol no Rust shim defines).
    What still blocks `HttpMethod` is one layer down: the façade body is
    compiled into `stdlib.bc` by the stdlib's own build, where the class is a
    locally-declared class and `self` is a struct pointer — while the user side
    now calls it with the `i64` handle. Unblocking needs the declaration-side
    lowering (`hir_builder::type_def::class`) to stamp the same verdict so the
    façade body compiles with the handle receiver. That reaches every class
    carrying an `extern "C" fn`, user classes included — an @architect call, not a
    local fix. `HttpMethod` stays parked on it.
  - **DayOfWeek** (datetime) deferred — low value vs the 7-branch int→enum
    facade + native-shim rename boilerplate.
  - *Cross-module enum + class reference at self-build is no longer a
    blocker:* prediscovery now captures enum declarations (with const-folded
    discriminants) and class-method signatures, and `scoped_path` /
    `lower_type_ref` synthesise an enum from metadata on demand, so a sibling
    module names an enum type, writes `Enum::Variant` (bare or imported), and
    calls a sibling class's methods at the same build pass. A still
    *module-qualified* variant path (`fs::SeekOrigin::END`, where the namespace
    is `fs::SeekOrigin` not a bare/imported `SeekOrigin`) stays unresolved —
    `scoped_path` treats it as a complex namespace; `use …::SeekOrigin;` then
    bare `SeekOrigin::END` works.
- **No virtual dispatch (documented behaviour, design pending).** A
  base-typed receiver always calls the base method — including
  `self.method()` inside a base-class method. User `trait`s are
  declaration-only: `implements` conformance is not checked and
  trait-typed values are rejected. The book presents inheritance
  as field/API reuse and avoids claiming polymorphism; revisit both
  together when RTTI-based dispatch lands.

- **`ThreadPoolExecutor` — sema wiring landed, dispatch still
  missing.** `stdlib_meta.bin` carries `trait` declarations
  (`1829d0a0`) and sema synthesises them on demand via
  `stdlib_class::synthesize_trait` (`6180bd74`,
  `lower_type_ref` falls back to `find_trait_any_module`
  when `User(name)` isn't a class). The conservative skip in
  `synthesize_module_namespace` was relaxed to allow trait
  refs through. Remaining work: validate
  `class X implements Y` conformance against the synthesised
  trait methods, and wire the actual `Runnable` callback
  ABI for `execute(task: Runnable)` — both gated on lambdas
  (§3.5).

- **`axle_mutex_destroy` codegen cabling missing.** Runtime FFI
  + `HirStmtKind::MutexDestroy` variant + codegen lowering all
  exist ; the cleanup-pass producer side (recognising a binding
  whose lifetime owns a mutex slot) is the open hook. No user
  surface today produces such bindings — `synchronized (lock)`
  operates on stable globals or struct fields, so the runtime
  registry doesn't grow under current programs. Will require
  wiring once a stdlib `Mutex<T>` user API lands.

- **Exception payload heap cleanup for subclass layouts > base
  size (sprint-01 MEMORY G-01).** Today every native throw shares
  one thread-local 24-byte placeholder ; once user-subclass
  exceptions carry their own fields (gated on field-inheritance,
  §11.4), each throw allocates a layout-matched instance via
  `libc::malloc` that must be freed at `axle_take_exception` /
  unhandled-handoff time. Track lifetime through the same
  ownership infra above.

- **DSE store-forwarding bookkeeping under watch.** The compound-assign
  init-store miscompile (`let mut x : f64 = 9.0; x /= three();`) no
  longer reproduces, but the implicated bookkeeping
  (`assignment::{compound, track_pending_store_for_dse,
  record_gep_store_forwarding}`) is still live; the exact repro is
  pinned as `tests/samples/compile_pass/optimize/compound_call_keeps_init_store.axle`.
  Nothing to do unless the tripwire reddens.

- **`axle_lsp` hover on inlined identifiers** — mitigation in
  place : LSP disables `inline_trivial` via
  `AnalyzeOptions::with_inline_trivial(false)`. Tripwire if the
  toggle is removed.
- **`axle_stdlib::handles::with_or_default` race window** —
  closure read while another thread frees the handle. Investigate
  during §16.1 concurrency-fixture sprint.
- **`#[axle_native]` proc-macro panic-cross-FFI = UB** — if a
  Rust `#[axle_native]` shim panics, unwinding crosses the C ABI. Covered as a
  by-product of the syscall layer chantier (§3.4) which routes
  every such shim through a `Result`-returning wrapper.
- **Cross-platform codegen (Windows MSVC vs Linux ELF vs macOS
  Mach-O)** — tests thin ; gated on CI matrix expansion.
- **A thrown exception object is never freed** — `throw Boom(7)` lowers to a
  bare `malloc` (`%T.Boom`) handed to `__axle_throw`, and no path frees it:
  not the `catch` that binds it, not the unwind chain, not
  `axle_future_cancel` (which removes a `Done` entry, frees a
  `result_owns_string` payload, and drops the `exception` field's
  `StashedException` — whose `ptr` is an independently-owned heap object with
  no `Drop`). Verified on the plain synchronous path: a `try { throw }
  catch { }` program's `-O0` IR contains one `@malloc` and zero `@free`. So
  every `throw` leaks its object, caught or not — the exception model has no
  owner for the thrown value. Consequence to keep in mind when auditing
  multi-exception paths (`Async::all` discards every non-first child
  exception): those discards leak nothing the normal catch path does not
  already leak, so they are not a separate bug — the single fix is to give
  the thrown object an owner (catch-binding drop glue + a discard path for
  the un-caught/abandoned cases).

---

#### 4.1 Handles cycle of life (P1)

- **Codegen emits automatic `close()`/`release` at scope end**
  for non-escaping bindings to `Closeable` classes and to all
  handle-backed stdlib collections. Today every `new HashMap()`
  in a loop leaks structurally — the registry was killed in the
  raw-pointer migration, but bare `Box::into_raw` returns still
  require an explicit free that codegen does not emit. Extend
  the existing `defer` / cleanup mechanism to the `Closeable`
  trait.

- **Type / generation tagging on handles.** Today a handle is a
  raw `i64` pointer with no in-band tag. Wrong-`T` dispatch is
  prevented only by codegen emitting the receiver-typed FFI
  symbol. A double-`close` is silent UB. Options:
  - `struct Handle { tag: u16, generation: u16, ptr: usize }`
    packed in 64 bits — costs one mask per access, gains UAF
    detection.
  - Or a process-wide `HashSet<i64>` of live handles checked in
    `with` / `with_mut` until codegen scope-end emission lands.
  Pick one before exposing handles in user-defined classes.

---

### 21.7. Un cast d'`enum` vers un entier dépend de l'ordre de déclaration 🟠

`b as i32` sur une valeur d'`enum` est rejeté — *invalid cast: cannot cast
Button to i32* — quand l'enum est déclaré **après** la fonction qui fait le
cast, et accepté quand il est déclaré avant.

```axle
enum Ev {
    Click(Btn),
    fn tag(self) : i32 {
        return match self { Ev::Click(b) => b as i32 };   // E0001 ici
    }
}
enum Btn : i8 { Left = 1, Right = 2 }                     // déclaré après
```

Déplacer `Btn` au-dessus d'`Ev` suffit. La classification du cast
(`hir_builder::expr::coerce::type_ops::classify_cast`) demande « ce
`User(id)` est-il un enum ? » **pendant** le lowering, et la passe 1 réserve
chaque id avec un placeholder `HirTypeDef::Struct` vide que la passe 3
remplace en ordre de déclaration : un type déclaré plus bas répond donc
« pas un enum ».

C'est la même famille que le `E0006` de l'appel statique et que la règle de
payload d'enum, tous deux corrigés : une règle qui lit la **définition** d'un
autre type ne peut pas s'exécuter pendant le lowering. Le correctif est du
même ordre — déplacer la classification du cast enum→entier vers un point où
le programme est complet, ou faire porter le verdict par le type lui-même.

Repro : `tests/samples/compile_pass/enums/payload_carries_enum.axle` lit son
payload avant-déclaré par égalité (`b == Button::Right`) précisément pour
contourner ça ; le cast y est écrit sur l'enum déclaré au-dessus.

### 21.8. `T | null` sur un type valeur **possédant une ressource** 🟢

La représentation taguée `{ i1 present, T value }` couvre maintenant les
types valeur, mais seulement ceux qui ne possèdent rien
(`HirProgram::is_inert_value_type`). Un `struct` portant une `string`, un
objet, un handle `Shared`/`Weak` ou un tableau est refusé par
`hir_checks::nullable_value` avec un message qui nomme la raison.

Ce qui bloque : la libération devrait être **conditionnée au drapeau
`present`**, et `drop_insertion` n'a pas de forme pour un teardown
conditionnel — il émet la libération d'un local possédant, pas « libère si
le flag est vrai ». Tant que cette forme n'existe pas, accepter le type
échangerait un diagnostic clair contre une fuite silencieuse.

Le jour où elle existe : le refus est une seule fonction
(`hir_checks/nullable_value.rs`), et la représentation est déjà là.

### 21.9. `==` entre deux `struct` est accepté par sema et n'a pas de lowering 🟠

```axle
struct Point { pub x : i32; pub y : i32; }
let a = Point { x: 1, y: 2 };
let b = Point { x: 1, y: 2 };
let same = a == b;
```

```
error[CODEGEN]: Internal codegen error: IR-assembly invariant violated:
cmp lhs coerces to int — sema↔codegen contract breach
```

Sema laisse passer la comparaison de deux valeurs `struct` ; `ops::cmp`
n'a de chemin que pour les scalaires, les pointeurs, les chaînes et les
enums, donc le cœur numérique reçoit un agrégat et l'invariant du kernel
tombe. L'utilisateur voit une erreur interne là où il devrait lire un
diagnostic.

Antérieur au tagged `T | null` sur les types valeur : la même source sans
`| null` échoue identiquement. Ce que ce chantier a changé, c'est
seulement que `Point | null == Point` y arrive maintenant par le chemin
nullable au lieu de mourir plus tôt.

Deux directions, à trancher : refuser en sema (E0xxx « pas d'égalité
structurelle ; dérivez `Eq` »), ce qui est cohérent avec `@derive(Eq)`
qui existe déjà et produit `equals` ; ou lower une comparaison
champ-à-champ. La première est la petite, et elle rend le message vrai.

### 22.2. `bincode` est mort : `stdlib_meta.bin` dépend d'un crate non maintenu 🟠

`bincode 3.0.0` n'est pas une version : c'est une pierre tombale. Le crate
publie un `lib.rs` qui ne contient qu'une erreur de compilation volontaire et
un README annonçant l'arrêt du développement. `2.0.1` reste fonctionnel — nous
y sommes — mais plus rien n'arrivera derrière.

Ce qui en dépend chez nous : la sérialisation de `stdlib_meta.bin`
(`axle_hir::stdlib_metadata`, encodé par `axle_stdlib/build.rs`, décodé au
démarrage du CLI) et les round-trips de `axle_hir::facts::*`. Le blob est
régénéré à chaque build, donc un changement de format n'est pas un problème de
compatibilité ascendante — c'est un remplacement mécanique, pas une migration
de données.

Trois successeurs proposés en amont, à trancher :

- **`wincode`** — compatible bincode, donc le moins de friction : le format et
  l'API se transposent presque littéralement.
- **`postcard`** — même esprit, choix de format différents (pensé embarqué).
- **`rkyv`** — désérialisation zero-copy. C'est celui qui changerait quelque
  chose pour nous : `stdlib_metadata()` est sur le chemin de démarrage de
  *chaque* invocation du compilateur, et le décodage y est du travail pur.

Mesurer d'abord ce que coûte le décodage au démarrage : si c'est négligeable,
`wincode` est la réponse et le chantier tient dans un commit ; si c'est
visible, `rkyv` justifie le sien.

