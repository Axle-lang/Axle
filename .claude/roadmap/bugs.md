# Bugs & correction 🐛

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Tout ce qui crashe, corrompt la mémoire ou miscompile — par sévérité décroissante.*

---

### 0.0.24. Résidus du chantier « provenance » (branche `fix/ownership-provenance`) 🟠

Le registre exige désormais une acquisition (`Origin`) avant d'accorder une
libération, et `drop_insertion` la déclare par une seule table
(`drop_insertion/acquisition.rs`). Ce qui reste, dans l'ordre du plan
(`~/.claude/plans/sleepy-chasing-alpaca.md`) :

1. **§40** — replier l'émission de `field_reclaim` dans la marche de
   `drop_insertion` (`handle_field_store.rs`), sur le registre de la fonction ;
   l'éligibilité (`FieldPlan`) reste un fait de programme. Supprimer la rangée
   de `checks_schedule.rs`, `EXPECTED_ORDER`, le variant `Transform`. Dans
   l'intervalle `field_reclaim::ledger::Accounting::record` origine ses
   générations en `Held`.
2. **Version** : entrée `[Unreleased]` **Fixed** remplie au fil des correctifs ;
   le passage en `[0.12.1]` et le bump du `Cargo.toml` restent une décision de
   publication, pas une tâche de correctif. Les pages d'aire (`sema/transforms/overview.md`,
   `memory/tiers/dynamic-arrays.md`) sont à jour.

Deux faits découverts en route, à ne pas perdre :

- `let a : T[];` sans initialiseur puis `a = malloc(..)` : la déclaration n'a
  pas de provenance, donc plus de libération (fuite sûre). Aucun sample du
  corpus n'écrit cette forme ; la règle à poser est une lecture avant-coup des
  affectations (« toute valeur affectée à `a` est une acquisition » ⇒
  `Allocated` à la déclaration), à côté d'`acquisition_of`.
- `returns_fresh::compute` **écrase** le stamp `returns_fresh_alloc` porté par
  les métadonnées stdlib : une fonction importée sans corps est `Unproven`, et
  son résultat possédé fuit chez l'appelant (déjà le cas avant ce chantier).
  L'amorcer depuis le stamp est un changement de comportement à mesurer sur le
  corpus (un `close()` écrit à la main plus un free ajouté = double free).

---

### 0.0. Kernel L0 / couche de faits partagés — résidus ouverts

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

### 0.05. Résidus des campagnes front-end

Ce qu'aucun correctif n'a fermé des campagnes front-end de juin–juillet 2026
(sema, types, ownership, dispatch, monomorphisation). Un constat corrigé n'est
pas ici : il porte sa garde (sample ou test) et son entrée de CHANGELOG. Les
hypothèses nommées vivent dans `reference.md`.

**Différé (avec raison, chemin scopé)** :
- **Stdlib metadata F1** : fix complet = `generic_body: Option<HirFunction>` → struct
  export shallow (retire le canal de drift ; le canary n'est que partiel). Massif (miroir
  de tout l'arbre HIR).

**Confirmés blocked / disproportionnés (investigués finement, non fixés)** :
- **VECTOR shuffle-via-variable** : exige de const-évaluer l'init d'une variable **au site
  du check dans `hir_builder`**, or `const_fold` tourne *après* (hir_passes) → infra absente
  à ce point. Edge case (latent codegen).
- **GENERICS B6 (clé cache = `Debug`)** : non-bug (le `Debug` dérivé est injectif
  aujourd'hui). Fix « clé structurelle » = cascade `Eq`+`Hash` sur `HirType` et tout ce
  qu'il contient (`FunctionSig`/`ArraySize`/…), OU clé-hash à **risque de collision** (pire).
  Disproportionné pour un smell.
- **VISITOR choke-points** : même le walker le plus simple (`break_continue`) a une
  sémantique **par-variant nuancée** (un `ForLoop` visite init/cond/update à profondeur
  *externe*, le corps à profondeur *interne*) — un classifieur `is_loop()` uniforme
  **changerait le comportement**. Refactor par-walker à haut risque (sûreté mémoire),
  pas un swap mécanique. Latent (aucun trou déclenchable).
- **CROSS F1** : « struct export shallow » pour `generic_body` = mirroir figé de **tout
  l'arbre HIR** (body = `HirBlock`/`HirStmt`/`HirExpr`), énorme. Le canary `size_of` reste
  la garde pragmatique.
- **RUNTIME S3-1** : même verdict que **Stdlib metadata F1** ci-dessus — un fix
  à quatre couches plus un bump de schéma pour une fuite bornée.

### 0.09. À `-O2`, un piège runtime sort avec -1 au lieu de 1 🟡

Tout programme qui abandonne par un piège (`axle_panic_oob`,
`axle_panic_narrow`, et par construction les autres, tous terminés par le
`exit(1)` de libc) rend `4294967295` au shell à partir de `-O2`, alors qu'il
rend bien `1` à `-O0`. Le message stderr est correct et identique aux deux
niveaux ; seul le code de sortie change. Une sortie *normale* n'est pas
touchée : `exit_code.axle` rend 0 à `-O2`.

Mesuré sur `compile_pass/arrays/index_one_past_the_end_traps.axle` et
`compile_pass/types/checked_narrow_traps_on_a_value_the_target_cannot_hold.axle`
(2026-09-07, Windows x86-64, `axle build -O 2` puis exécution) :

| Niveau | stderr | code |
|---|---|---|
| `-O0` | `axle: index 5 out of bounds for length 4` | 1 |
| `-O2` | identique | -1 |

Un CI qui distingue « a échoué comme prévu » d'un crash lit ce code, et une
`EXPECTED_EXIT: 1` ne le voit pas : le corpus compile au niveau par défaut.
Piste : ce que devient le `call` + `unreachable` du bloc d'abandon une fois
les attributs runtime (`noreturn`, `cold`) appliqués — comparer le module
`-O0` et `-O2` autour de l'appel avant de toucher au runtime.

Garde à écrire avec le fix : le corpus `EXPECTED_EXIT` rejoué à `-O2` sur
les échantillons qui piègent, rouge aujourd'hui.

### 0.08. Un élément de classe possédée aliasé entre deux buffers est libéré deux fois 🔴

`dst[j] = src[i]` sur deux tableaux d'une classe **possédée** copie le
pointeur sans co-propriété : rien n'incrémente (une classe possédée n'a pas
de compteur), et les deux tableaux libèrent l'objet à la sortie de portée.
Double-free, en code sûr, sans `unsafe`. Repro minimal :

```axle
class Node { pub(file) n : i32; constructor(v : i32) { self.n = v; } }

fn main() : i32 {
    let src : Node[] = malloc<Node>(1);
    let dst : Node[] = malloc<Node>(1);
    src[0] = new Node(5);
    dst[0] = src[0];          // alias, pas de transfert
    return 0;                 // les deux slots libèrent — exit 127
}
```

`Shared<T>` (mesuré : le `RefcountInc` est bien émis) et `string` (mesuré)
sont corrects ; c'est la classe possédée — la seule sorte d'élément qui
n'a ni compteur ni move — qui manque. La forme
`setUnchecked(dst, j, getUnchecked(src, i))` est identique à la garde de
bornes près, les rewrites d'ownership lisant la forme du nœud et non
`BoundsCheckPolicy` : elle ne mérite donc pas de porte à elle.

Deux directions, aucune tranchée :
- **Refuser la lecture.** `src[i]` en position de valeur sur un élément de
  classe possédée est un move ou rien — c'est le choix Rust. Casse le code
  qui lit un champ à travers (`src[i].n`), sauf à distinguer projection et
  valeur.
- **Reconnaître le move.** Étendre le rewrite d'ownership à une source
  `Index`, avec le fait « le slot source est abandonné » — interprocédural
  dès que le tableau traverse un appel, la même machinerie que le résidu
  `element_reclaim` du §2.

Garde à écrire avec le fix : un sample `compile_pass/memory/` observant la
destruction par compteur (modèle
`arrays/concat_fresh_plain_shared_element_freed.axle`), rouge aujourd'hui.

### 0.07. Narrowing casts — what the proof does not reach yet 🟡

`as` is refused when sema proves no value of the target's width is the
operand (`type_ops::report_provable_truncation`). Two shapes it cannot
reach, each with the reason:

- **A `let` binding carries no range.** `let x : i32 = 300; x as i8` still
  truncates in silence, where the same code with `const` is refused: only a
  `const` binds its initialiser's range into `BoundsScope`, because a `let`
  would need the range invalidated at every write. The invalidation is the
  work — and the same scope feeds bounds-check elision, so a wrong
  invalidation there is a missing guard, not a missing diagnostic.
- **An unprovable narrowing is silent, and that is the deliberate half.**
  `(c - first) as i8` with `first` unbounded truncates: refusing it would
  reject every masked and bounded narrowing. The opt-in is
  `narrowChecked<T>(x)`, which traps instead. What is still missing is the
  *warning* — a way to be told which `as` in a file the compiler could not
  prove, without changing any of them. Sema has no warning channel
  (`SemanticError` is always an error; the `W0xxx` codes in
  `axle_diagnostics` have no producer), so that is the work: a severity on
  the diagnostic, a CLI flag to raise it, and a decision about which
  unprovable narrowings are worth naming.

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
- **Un élément de classe possédée copié d'un buffer à un autre est libéré
  deux fois — en code sûr.** Voir §0.08, qui porte le repro. La forme
  `setUnchecked(dst, j, getUnchecked(src, i))` est la même à la garde de
  bornes près : les rewrites d'ownership lisent la *forme* du nœud, pas
  `BoundsCheckPolicy`. Aucune porte côté intrinsèques — refuser l'écriture
  `unsafe` d'un bug que l'écriture sûre a aussi enverrait l'auteur vers celle
  qui plante.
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

## §27 — La confidentialité des champs s'arrête au seuil du stdlib

`is_field_visible_here`
([`access.rs`](../../crates/2-sema/axle_sema/src/hir_builder/expr/access_grp/access.rs))
rend `true` pour tous les barreaux quand `ctx.is_stdlib_module`. Le
drapeau n'est posé que si la **source compilée** est un module du stdlib,
donc il n'accorde rien au code utilisateur — mais à l'intérieur du
stdlib, un champ ne protège personne : les 44 fichiers ne portent aucun
marqueur et un module en lit librement un autre.

Ce n'est pas un trou de sûreté, c'est une dette d'hygiène : le jour où le
stdlib est annoté, le court-circuit se retire et la règle vaut partout.
La marche à suivre pour vérifier que l'annotation est complète est de
retirer l'estampille et de constater que le stdlib compile encore — un
échantillon qui passe **avec** le court-circuit ne prouve rien.

## §28 — Un littéral de struct initialise un champ que le site ne voit pas

`S { champ: … }` n'est pas passé par `lookup_field` : le littéral
construit la valeur entière et pose chaque champ par son nom, sans
consulter le barreau. L'**écriture** à travers une valeur existante est
refusée, la **construction** ne l'est pas.

Refuser la construction mettrait la migration sur le geste le plus
courant du corpus, pour un gain faible : le littéral pose une valeur
neuve, il ne franchit pas une encapsulation déjà établie. À décider
volontairement, pas par omission — d'où cette entrée.

## §29 — `&param` ne compte pas comme une mutation pour E0281 🟢

`hir_checks/ownership/mutate.rs:42` lit `lvalue_write_target`, qui rend une
*destination* et jamais un `ExprWrite::AddrOf` — livrer une adresse nomme un
opérande, pas une destination. Donc `&p` sur un paramètre `borrowed` ne déclenche
pas E0281, alors qu'un store à travers ce pointeur mute exactement ce que le
diagnostic protège.

Ce n'est pas un trou de solidité : la couche mémoire ne s'appuie pas dessus, et
tout ce qui en dépend (LICM, CSE, l'élision de bornes, la preuve de terminaison,
la propriété des `String` FFI, les idiomes tableau) lit `axle_hir_facts::place::addr_taken`.
C'est une question de **complétude de diagnostic**, et donc de langage : élargir
E0281 rejette des programmes acceptés aujourd'hui. À trancher volontairement, avec
un `compile_fail` qui fixe la réponse — pas en effet de bord d'un refactor.

## §37 — Résidus de balayage, front-end et codegen 🟡

Constats remontés par balayage, avec leur site cité. **Seul §36 ci-dessus a
été reproduit à la main** ; ceux qui suivent portent la repro du balayage et
demandent chacun leur propre échantillon avant d'être attaqués.

- **Sur-alignement en arène** — une classe portant un champ `f64x4`, promue en
  arène : `-O0`/`-O1` correct, `-O2`/`-O3` SIGSEGV.
  `alloc/arena_alloc.rs:77` borne l'alignement à 16 pendant que le store garde
  `align 32`.
- **`obj?.field` sur un champ de type nullable inverse la branche** — `-O0` rend
  3, `-O2` rend 7. `load_abi_attrs.rs:135-138` pèle le `Nullable` pour
  `SafeField` sans condition, donc un champ déclaré `Leaf | null` reçoit
  `!nonnull` / `!dereferenceable`.
- **Réassigner un paramètre `own` fuit chaque valeur remplacée** —
  `local_reclaim.rs:64-72` ne balaie que `f.locals`, jamais les paramètres.

---


## §46 — Une liaison `T[]` promue en stockage inline garde son slot quand on la re-lie 🟠

`let a : i32[] = i32[8](0);` est typé par son **initialiseur**, donc le slot est
un `[8 x i32]` inline. Un `a = malloc<i32>(4)` plus loin écrit un pointeur
par-dessus les deux premiers éléments, chaque `a[i]` ultérieur adresse toujours
le tableau inline, et le buffer fuit.

`hir_builder::rebound` a fermé la moitié qui se voyait : une liaison que le
corps re-lie garde désormais le type que sa déclaration a écrit, donc la
promotion ne s'applique plus quand un `a = …` est visible dans le corps. Ce qui
reste ouvert est ce que ce scan ne voit pas — une re-liaison via un chemin que
`rebound_names` ne compte pas, ou une promotion décidée sur une déclaration
dont le corps n'est pas encore lu.

Côté codegen le store est **émis tel quel**, par
`StoreShape::PromotedArrayRebind` (`assignment/store_shape.rs`) : aucune
conversion n'est honnête pour cette forme, et le comportement du programme
repose aujourd'hui sur les octets qu'elle écrit. Le bras existe pour que
l'exception soit visible au site plutôt que noyée dans un prédicat qui élargit
en silence ce que le store vérifié accepte — il n'est pas le correctif.

**Le correctif est en sema**, où la promotion est décidée : un slot dont la
forme peut changer sous le pied du programme ne doit pas être choisi sur la
seule foi de l'initialiseur. Le supprimer côté codegen supprimerait le bras et
sa mention dans `assign`.

**Le garde qui manquera** : un `compile_pass` qui promeut, re-lie par un chemin
que le scan AST ne voit pas, puis lit — et qui assert la valeur, pas seulement
la compilation.


---


## §47 — Un `inbounds` est revendiqué sur un indice qu'aucune longueur ne borne 🟠

`mem::index::gep` produit désormais la preuve sur laquelle repose son
`getelementptr inbounds` (`kernel::InBounds`), et un chemin ne peut pas la
produire : un receveur estampé `Checked` par sema mais dont la source de
longueur est `HirLenSource::Unknown` — un `HeapOwned<T>` scalaire indexé comme
un pointeur brut. Rien dans le programme ne dit combien d'éléments il a, donc
il n'y a pas de longueur à comparer, aucune garde n'est émise, et la
revendication est faite quand même :

```rust
(Checked, HirLenSource::Unknown) =>
    InBounds::assume_static("no length exists for this receiver; unbacked")
```

Ce n'est pas une régression — le site émettait déjà un `gep inbounds` non
gardé, et le mécanisme `InBounds` est ce qui l'a rendu **greppable** au lieu de
le laisser en paragraphe. Mais `inbounds` est une promesse : sur un indice qui
peut sortir de l'allocation, LLVM est en droit de replier contre elle, y compris
en supprimant une garde de bornes quelques instructions plus loin — un trap
propre devient une lecture fausse.

**Deux sorties, à trancher.** Donner une longueur à cette forme (une garde
dynamique lue sur l'allocation, ce qui suppose un en-tête que ce buffer n'a
pas), ou retirer `inbounds` de ce seul chemin — ce qui coûte le repliement que
`inbounds` autorise, sur une forme rare, et rend la revendication vraie. La
seconde est la petite, et elle est celle qui ne ment pas.

**Le garde qui manquera** : aucun échantillon n'exerce aujourd'hui un
`HeapOwned<T>` scalaire indexé hors bornes ; la preuve que le repliement mord
demande un test-IR à `-O2`, pas un code de sortie.

---

## §57 — Sur un unix sans `futex`, l'attente des primitives de synchronisation est une sieste 🟡

`concurrency/sync/sys_unix.rs` ne parque un thread que sous Linux
(`SYS_futex`). Le repli des autres unix — macOS d'abord — est une sieste de
`FALLBACK_NAP` (200 µs) et un `wake` vide. `Condvar::wait` sans borne revient
donc toutes les 200 µs : les quatre workers du pool d'offload, une fois parqués,
reprennent le mutex de la file, revérifient, et se rendorment, à raison de
plusieurs milliers de réveils par seconde et par worker pour toute la vie d'un
programme qui a déchargé une opération une fois. `Pool::wait_for_completion` et
`RawMutex::lock_contended` se dégradent de la même façon.

L'en-tête du module annonce le compromis mais en sous-estime le coût : les
primitives `std` / `parking_lot` qu'il remplace parquaient correctement sur
macOS. Le repli juste est `pthread_mutex_t` + `pthread_cond_t` (dans `libc`,
sans `std`), ou `__ulock_wait` / `__ulock_wake` sur Darwin.

**Le garde qui manquera** : rien ne mesure les réveils d'un pool inactif. Un
test du runtime qui compte les tours de `worker_loop` sur un pool sans travail
pendant une durée fixe, exécuté sur la matrice macOS, est ce qui empêchera un
retour à la sieste.

---

## §58 — Sous Windows, `axle profile` n'a que le chemin échantillonné, qui exige l'élévation 🟡

`profile/windows.rs` ne lit ni `spec.instrument` ni `spec.dump_path` : il pose
`dump_path: None` sur ses deux sorties (lignes 96 et 139) et n'exporte jamais
`ENV_PROFILE_OUT` au processus fils, là où `profile/linux.rs:68` le fait. Le
chemin instrumenté — les deux hooks émis par le compilateur, l'arbre d'appels,
le flamegraph mémoire — n'existe donc pas sur cette plateforme.

Ce qui reste est `blondie`, et une session ETW noyau demande
`SeSystemProfilePrivilege`. Depuis un shell ordinaire — le cas courant — la
commande répond `no samples: blondie ETW session failed (NotAnAdmin)` et rend
la montre du superviseur, pas un profil. Le CHANGELOG annonce l'inverse (« rien
n'est demandé au noyau : pas de session ETW élevée »), ce qui est vrai du
mécanisme et faux de cette plateforme.

**Ce que ça demande** : refléter dans `windows.rs` la branche instrumentée de
`linux.rs` — compiler avec les hooks, poser `ENV_PROFILE_OUT` sur l'enfant,
relire le dump, rendre `dump_path: Some(..)`. Le côté runtime est déjà
multiplateforme : `profile/dump.rs` lit sa destination par `os_env` et écrit
par un hook `libc::atexit`, tous deux disponibles sous Windows.

**Le garde qui manquera** : `test_profile_names_the_functions_in_its_call_tree`
est aujourd'hui le seul témoin, et il échoue sous Windows pour cause de
privilège — donc il ne distingue pas « ETW refusé » de « chemin instrumenté
absent ». Un test du chemin instrumenté, qui ne demande aucune élévation, est
ce qui fermerait les deux questions à la fois.
