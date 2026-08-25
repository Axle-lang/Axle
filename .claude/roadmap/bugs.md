# Bugs & correction 🐛

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Tout ce qui crashe, corrompt la mémoire ou miscompile — par sévérité décroissante.*

---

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

**Aucune des deux lectures n'est disponible.** L'absence de promotion ne veut
dire ni « échappée » (la fuite ci-dessus) ni « non échappée » : enregistrer un
nettoyage pour tout `HeapAlloc` survivant quand la promotion n'a pas tourné
double-free **onze** samples — `spawn_nested_class_field`, les trois `arena_*`,
`for_of_outer_local_alias_cross_iteration`, `arraylist_class_elements_distinct`,
`stack_dtor_realias_no_double_free`, `promote_object_into_spawn_stays_heap`. Ce
sont des allocations qui s'échappent réellement, par des chemins que les skips
`moved_out` / `explicit_freed` ne couvrent pas. La raison est que le fait n'est
pas sur le programme : `escape::promote_stack_allocations`
(`hir_passes/escape/mod.rs`) calcule l'ensemble échappé dans une variable locale
et le promoteur le consomme sur place.

**Le correctif** est de scinder la passe : une **analyse obligatoire** qui
estampille quelles allocations s'échappent, et une **promotion optionnelle** qui
réécrit les autres. `drop_insertion` lit alors l'estampille au lieu de
`Walker::escape_unproven` (dérivé de `analyses_run.escape_promotion`, donc de
« la promotion a-t-elle tourné », pas de « ce local échappe-t-il »), et
`EscapePromote` / `CtorInline` deviennent honnêtement `Optimise` au lieu du
`Lower` que `Transform::tier` (`hir_passes/transform.rs`) leur donne avec ce
raisonnement écrit au verdict. C'est un refactor de `hir_passes::escape`
(collector / promoter / arena), pas une retouche.

Tant que le fait manque, la configuration sans promotion n'est pas une
configuration : `Transform::is_mandatory` la fait refuser aux deux frontières
qui acceptent un « tourne sans X » — `TransformsToggle::try_disable` côté typé,
`axle_matrix` côté texte — et `drop_insertion::run` refuse un programme qui
l'atteindrait quand même, plutôt que de choisir en silence l'un des deux torts.
Reclasser sans scinder rougit
`crates/6-tools/axle_cli/tests/integration/opt_floor_equivalence.rs` dans les
deux sens : treize samples si le chemin tas fuit, onze s'il double-free.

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
`peel_to_local` (`drop_insertion/collectors.rs`), qui rend `None` pour un accès
de champ : le `Free` est émis tel quel, et `ExplicitFreeCollector` — qui
n'accepte qu'un `Local` nu — ne désamorce donc pas la destruction synthétisée de
`Box`. L'IR porte deux `__axle_runtime_huge_free` sur la même base.

Trois graphies partagent la panne, et une seule est sûre : `free(bx.data)`
depuis l'extérieur et `fn release(self) { free(self.data); }` libèrent deux
fois ; `drop() { free(self.data); }` est correctement supprimé. C'est
l'orthographe, pas la propriété, qui décide — exactement le mode de dérive que
la doctrine nomme (« dérive un fait de la propriété, jamais de la graphie »).

E0514 ne couvre pas le cas : son seul émetteur
(`hir_checks/ownership/flow/walk/stmt.rs`) abandonne dès que la clé n'est pas un
**paramètre**, et `key_of` ne reconnaît que `PlaceRef::Local` / `PlaceRef::Param`
— une place de champ est ignorée en silence. Aucun sample ne libère un champ
hors de `drop()`.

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

Le chemin est validé (§0.0.6) mais jeté avant de pouvoir sélectionner.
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

`let n : i32 = println("x");` construit, et `let s : string = println();`
s'échappe en erreur interne de codegen
(`axle_printf_s already declared as "i32 (ptr, i8)"`).

L'appel est pourtant bien typé : `return_type_for` rend `None` pour un builtin à
`ret: None` et le site de lowering le replie sur `HirType::Unit`
(`hir_builder/expr/dispatch/calls/return_ty.rs`). Ce qui laisse passer, c'est
l'assignabilité : `(AssignContext::VariableInit, Unit, _) => Some(true)`
(`assignability/rules.rs`) fait absorber une **source** `Unit` par n'importe quel
slot. Correctif : refuser la source `Unit` en `VariableInit` comme `Return` la
refuse déjà en cible, et laisser le message qui existe le dire.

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

- **Fuite ownership des collections — généralisation owned-class** 🟡 — séparée
  du §2. Le mécanisme existe pour l'élément `string` et pour `Shared<U>` : leaf
  `ArrayElementCleanup::FreeString`, stamp d'instance
  `HirProgram::owned_string_array_fields` lu par `synth_dtor`, et nœud
  `HirStmtKind::ReclaimSlot { place, cleanup }` inséré avant chaque store
  d'écrasement par `element_ownership::insert_reclaim_and_mark_moves` sous le
  gate public-mutator.

  **Ce qui manque** — la généralisation à l'élément owned-class (`HeapOwned<U>[]`).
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

### 0.05. Sprint-11 bug residuals

Ce qui reste ouvert des rapports de `.claude/audit/bugs/`.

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
- **RUNTIME S3-1** : même verdict que **Stdlib metadata F1** ci-dessus — un fix
  à quatre couches plus un bump de schéma pour une fuite bornée.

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
- **Sound mono-thread mutex elision** (`concurrency/mutex.rs`). `axle_mutex_lock`
  / `_unlock` prennent l'entrée de registre par clé à chaque appel, sans chemin
  rapide mono-thread. L'élision naïve — la conditionner à un instantané global
  `threads_spawned()` — est **non sûre** : l'instantané est falsifiable par un
  `spawn` *à l'intérieur* du bloc `synchronized` tenu, qui bascule le drapeau
  en pleine section critique ; un thread pair rejoignant la même clé ne trouve
  aucune entrée enregistrée et « acquiert » un mutex neuf non contendu (mises à
  jour perdues, exclusion mutuelle rompue). Une élision sûre doit se clefer sur
  une contention *par verrou* (cette clé a-t-elle jamais été contendue ?) —
  différée jusqu'à ce que ce signal existe.

### 0.1. Sprint-08 drop/refcount — end-to-end sample proof (deferred)

Deux formes n'ont pas de preuve `compile_pass` de bout en bout :

- le single-free `FreeArray` sur un tableau **rendu par un appel** puis aliasé
  (`let b = make(); let a = b;`). `array_local_aliased_one_free.axle` couvre
  l'alias de déclaration au-dessus d'un `malloc` direct, et
  `arrays/dynamic_array_heap_literal.axle` couvre le tableau rendu par un appel,
  mais aucun ne compose les deux ;
- le single weak-dec sur un alias **local** de `Weak<T>` (`let w2 = w1;`).
  `weak_field_projection_alias_dec_once.axle` couvre l'alias de projection de
  champ ; aucun sample ne lie deux locaux `Weak`.

### 0. ACTIVE WORKLIST — UAF / leak teardown blockers

Chaque étape a pour porte de fusion les tripwires anti-double-free
(`cargo test -p axle_cli --test integration` compile et exécute tout le
corpus ; un double-free s'y voit en sortie `None`/SIGSEGV).

**B4-fix — valider la garde du handle déplacé dans un callee async.** Un callee
**async** capture le handle par valeur dans sa frame coroutine, et le teardown
de frame ne libère que les champs `string` ; sans la lecture async-aware
(`collect_moved_out` → `OwnershipFacts::retains_arg_async`), le
`CloseStdlibHandle` de fin de portée émet un close de repli qui court contre le
`peer.close()` du handler (double-free / SIGSEGV, vu sur `tests/http_server`).
⚠️ La garde
`tests/samples/compile_pass/concurrency/async_socket_moved_into_handler.axle`
est écrite mais **jamais exécutée** : vérifier qu'elle rougit sans le fix et
passe avec (`cargo test -p axle_cli --test integration`) avant de clore. Doc :
[`sema/transforms/async-lowering.md`](../docs/sema/transforms/async-lowering.md)
§"Why this position".

**B-S2 — propagation vers un `try` de la *même* frame** (fuite seule, jamais un
double-free). Un appel qui lève depuis un `try` de la frame courante n'entraîne
pas les locaux possédants déclarés dans ce `try` :
`exceptions/post_call_check.rs` n'appelle `emit_call_site_unwind_cleanups` que
sur la branche sans `try`, et la pile de nettoyage de codegen ne porte qu'une
variante (`Cleanup::MutexUnlock`, `ctx/emit_state.rs`). Le cœur et le cas
ctor-throw sont en place — voir
[`memory/runtime/destructors.md`](../docs/memory/runtime/destructors.md)
§"Owned-local cleanup on a propagated exception".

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

- 🟡 **`tests/http_server/README.md` §"What the numbers show" attend une mesure
  Linux.** L'agenda de perf de la section — tampon de réponse réutilisable /
  sur la pile, frame coroutine mutualisée — repose sur un écart que la seule
  mesure disponible ne trouve plus : une exécution Windows (`windows.sh`,
  `-O3`, les trois serveurs octet pour octet identiques, 0 erreur) met Axle à
  parité dans les deux régimes — `ITERS=1.5M` → 819.6 rps contre C 814.9 /
  Rust 825.1 ; `ITERS=200k COUNT=10000` → 4196.0 rps contre C 4269.0 / Rust
  4254.8, soit 1,7 % de C et non 2–3×. La section porte un bandeau qui dit que
  l'agenda est une hypothèse, pas une liste de tâches. Rejouer `./linux.sh` et,
  si la parité se confirme, réécrire la section sur la position mesurée et
  supprimer les paragraphes d'agenda.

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
- **Owning collections (`Shared<U>` elements) — one leak, one fragile signal.**
  `ArrayList`/`HashMap`/`HashSet<Shared<U>>` add/get/iterate/grow/rehash/set/
  removeAt are sound (`instantiate::element_ownership` inc + destructor dec,
  drop-counter samples).

  (a) **The surviving leak is on the abandoned buffer**, not on an
  overwrite. `clear` (meta reset) and `remove` (tombstone) leave the element
  *unreachable but still live* in the backing buffer; it is released only by the
  destructor's full-capacity sweep. When a `__rehashInto` / `__growTo`
  intervenes first, it copies only the **live** entries and the abandoned buffer
  is released **bare**: it is bound to a local (`oldData` / `oldMeta` /
  `oldKeys` / `oldVals`) and dropped at scope exit with no per-element cleanup,
  so those elements go on the floor. Measured with drop-counter repros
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
- **Un champ typé trait ne porte pas de propriété.** `source : own InputStream`
  parse, mais le qualificatif est perdu au lowering : le parser rabat `own` et
  `shared` sur le seul booléen `StructField.is_shared`
  (`axle_parser/src/declarations/structs/class.rs`), et `type_def::lower_field`
  ne lit ni l'un ni l'autre — il construit `HirField { name, ty, span,
  visibility }`. Le cas dangereux est refusé plutôt que miscompilé : un champ
  dont le trait a un implémenteur de classe réel est rejeté par
  `hir_checks::trait_field_gate` (E0709), un champ sans implémenteur par E0605,
  un champ à valeur boxée (§5.11.5) est autorisé — memory-safe, fuite
  conservatrice — et `compile_pass/oop/primitive_to_trait_value_escaping.axle`
  est le garde de ce dernier partitionnement.

  **Reste à faire** — la tranche champ possédé / emprunté qui débloque
  `BufferedInputStream` / `BufferedOutputStream` (§11.2) :
  (1) AST/parser : porter une propriété à trois valeurs sur le champ (`own` /
  emprunt simple / `shared`) ; (2) sema `lower_field` : envelopper le type du
  champ par tier (`own`→`HeapOwned(User(trait))`, `shared`→`HeapShared(...)`,
  simple→`Borrow(...)`), pour que la machinerie champ-pointeur / refcount / drop
  existante le transcrive ; (3) brancher `calls::trait_box::try_box_coercion` au
  site de store de champ (`expr/assignment/mod.rs::assign`, entre le lowering du
  rhs et `check_assignable`, miroir de `var_decl.rs`) ; (4) le single-free d'un
  champ `own` demande la **représentation trait possédée** différée (libérer un
  `HeapOwned(User(trait))` exige un destructeur dispatché par RTTI — le même trou
  que §5.11.5 diffère), donc la tranche vue-empruntée (fuite acceptée,
  memory-safe) passe d'abord et la tranche possédante suit. En attendant,
  `std/io` garde ses enveloppes texte fichier-seulement (`BufferedReader` /
  `BufferedWriter` / `PrintWriter` sur un `FileInputStream` /
  `FileOutputStream`, vol de handle).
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
  - **Chemin de variante module-qualifié** (`fs::SeekOrigin::END`, où l'espace
    de noms est `fs::SeekOrigin` et non un `SeekOrigin` nu ou importé) : non
    résolu — `scoped_path` (`hir_builder/expr/leaves/scoped_path.rs`) le traite
    comme un espace de noms complexe. Contournement : `use …::SeekOrigin;` puis
    `SeekOrigin::END` nu.
- **`ThreadPoolExecutor` — le callback `Runnable` n'a pas d'ABI.**
  `execute(task : Runnable)` et `Thread.start()` sont déclarés et lèvent
  `UnsupportedOperationException` : router une fermeture Axle à travers un
  trampoline Rust n'est pas fait. Gaté sur les lambdas (§3.5).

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

- **`axle_stdlib::handles::with_or_default` race window** —
  closure read while another thread frees the handle. Investigate
  during §16.1 concurrency-fixture sprint.
- **`#[axle_native]` proc-macro panic-cross-FFI = UB** — if a
  Rust `#[axle_native]` shim panics, unwinding crosses the C ABI. Covered as a
  by-product of the syscall layer chantier (§3.4) which routes
  every such shim through a `Result`-returning wrapper.
- **Cross-platform codegen (Windows MSVC vs Linux ELF vs macOS
  Mach-O)** — tests thin ; gated on CI matrix expansion.

---

#### 4.1 Handles cycle of life (P1)

- **Type / generation tagging on handles.** Today a handle is a
  raw `i64` pointer with no in-band tag. Wrong-`T` dispatch is
  prevented only by codegen emitting the receiver-typed FFI
  symbol. A double-`close` is silent UB. Options:
  - `struct Handle { tag: u16, generation: u16, ptr: usize }`
    packed in 64 bits — costs one mask per access, gains UAF
    detection.
  - Or a process-wide `HashSet<i64>` of live handles checked in
    `with` / `with_mut`.
  Pick one before exposing handles in user-defined classes. Le teardown
  automatique n'est pas la réponse : la libération d'un `Closeable` est un
  devoir de l'auteur, tenu par E0511 (`hir_checks/closeable_check.rs`), et un
  local de classe handle non aliasé reçoit son `CloseStdlibHandle` de fin de
  portée.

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

Déplacer `Btn` au-dessus d'`Ev` suffit. Le lowering du cast
(`hir_builder::expr::coerce::type_ops`, prédicat `is_enum_type`) demande « ce
`User(id)` est-il un enum ? » **pendant** le lowering, et la passe 1 réserve
chaque id avec un placeholder `HirTypeDef::Struct` vide que la passe 3
remplace en ordre de déclaration : un type déclaré plus bas répond donc
« pas un enum ».

C'est la même famille que le `E0006` de l'appel statique et que la règle de
payload d'enum : une règle qui lit la **définition** d'un autre type ne peut pas
s'exécuter pendant le lowering. Le correctif est du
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
`hir_checks::nullable_repr` avec un message qui nomme la raison.

Ce qui bloque : la libération devrait être **conditionnée au drapeau
`present`**, et `drop_insertion` n'a pas de forme pour un teardown
conditionnel — il émet la libération d'un local possédant, pas « libère si
le flag est vrai ». Tant que cette forme n'existe pas, accepter le type
échangerait un diagnostic clair contre une fuite silencieuse.

Le jour où elle existe : le refus est une seule fonction
(`hir_checks/nullable_repr.rs`), et la représentation est déjà là.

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

Sema laisse passer la comparaison de deux valeurs `struct`
(`hir_builder/expr/binary/cmp.rs` : User↔User passe par identité) ;
`hir_codegen/ops/cmp.rs`
n'a de chemin que pour les scalaires, les pointeurs, les chaînes et les
enums, donc le cœur numérique reçoit un agrégat et l'invariant du kernel
tombe. L'utilisateur voit une erreur interne là où il devrait lire un
diagnostic.

La forme nullable n'y change rien : `Point | null == Point` atteint le même
cœur numérique par le chemin nullable.

Deux directions, à trancher : refuser en sema (E0xxx « pas d'égalité
structurelle ; dérivez `Eq` »), ce qui est cohérent avec `@derive(Eq)`
qui existe déjà et produit `equals` ; ou lower une comparaison
champ-à-champ. La première est la petite, et elle rend le message vrai.

### 21.10. `solve_forward` reste sans consommateur : le domaine des slots n'est pas un treillis 🟠

Le préalable est levé — `hir_shared::cfg_descent` construit un `BuiltCfg`, et
deux passes le pilotent (`drop_insertion::local_cfg`,
`loop_bounds_hoist::every_iteration`). Ce qui retient `solve_forward` n'est plus
l'absence de graphe : c'est son domaine.

`worklist::solve_forward` exige un domaine **monotone**. Celui de
`local_flow` ne l'est pas, et `meet_slot` le montre :

| paire | résultat | direction |
|---|---|---|
| `Unique ⊓ Aliased` | `Aliased` | **monte** — un alias sur un chemin alias au merge |
| `Bottom ⊓ Unique` | `Bottom` | **descend** — indéfini sur un chemin ⇒ non récupérable |

Les deux lectures sont voulues, mais ensemble elles ne forment pas un ordre.
Mesuré, pas supposé : câbler `solve_forward` répond `NonMonotone` sur une
chaîne de deux nœuds, et le solveur refuse de rendre un état — correctement.

**La piste, et elle est structurelle.** `Bottom` mêle deux questions : *ce slot
est-il défini ici ?* et *sa valeur est-elle unique ?* Portée ailleurs, la
première laisse `Unique ⊑ Aliased`, qui est un ordre. Le dépôt a déjà la forme
pour ça — un fait stampé sur le HIR plutôt que redérivé dans un treillis (le
contrat fondateur, CONV-001…004) : un champ par local disant à quel point il
est défini, ou une pré-passe d'affectation définie dont ce solveur lirait le
résultat au lieu de le recalculer avec sa propre valeur de fond.

Le gain n'est pas cosmétique. `forward_dataflow_converged` rend un état plus un
drapeau ; `Solved` rend un état **ou rien**, et un `Capped` lu comme une preuve
est exactement ce qui émet un reclaim sur un chemin qui tient encore la valeur.
Ce que la passe fait aujourd'hui à la main (`if !fx.converged { return None }`)
deviendrait la seule lecture possible.

`PostDomTree` n'est plus du lot : `loop_bounds_hoist` lui demande « cet accès
tourne-t-il à **chaque** itération », et la réponse manquait — un `arr[i]` sous
un `if` justifiait un précontrôle qui abandonnait un programme sans faute.

Restent `DomFrontier` et `LoopForest`, et pour eux le constat n'est pas un
blocage mais une **absence de question**. Cherchée, pas supposée :

* `DomFrontier` place les φ, et Axle laisse `mem2reg` faire la SSA. Son autre
  lecture — « où un fait prouvé en `b` cesse de valoir » — est celle de
  `bounds_dom`, qui la tient syntaxiquement sur une *région* d'expressions, un
  grain plus fin que le bloc ; la traduire en frontière de dominance perdrait de
  la précision au lieu d'en gagner.
* `LoopForest` donne le **corps** d'une boucle et `irreducible_edges()` comme
  issue de secours. Axle est structuré : le corps est le sous-arbre HIR, exact
  et gratuit, et aucune arête irréductible ne peut naître d'un langage sans
  `goto`. Les quatre lecteurs plausibles n'en veulent rien — `licm` ne hisse
  qu'un `let` de premier niveau et tranche la spéculation par la
  non-trappabilité (`load_hoist::contains_trapping_load`), pas par
  l'appartenance au corps ; `loop_invariant_divisor` est une porte de
  *performance* (c'est le LICM de LLVM qui hisse, et un mauvais verdict ne peut
  pas rendre le programme faux) ; `bounds_redundancy` épingle sa variable
  d'indice comme jamais écrite de toute la fonction, ce qui rend l'itération
  sans objet ; et `loop_bounds_hoist` pose désormais sa question à
  `PostDomTree`.

Les câbler tiendrait de la décoration, et une décoration dans un moteur de
sûreté est pire qu'un vide : elle donne à lire une garantie que personne
n'exerce. Ils restent en place, testés, en attendant un lecteur qui ait
réellement leur question.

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
