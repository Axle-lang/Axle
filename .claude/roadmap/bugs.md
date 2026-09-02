# Bugs & correction 🐛

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Tout ce qui crashe, corrompt la mémoire ou miscompile — par sévérité décroissante.*

---

### 0.0.20. `dtor_elided_containers` est une rétention qui vit hors du registre 🟢

`HirProgram::dtor_elided_containers: HashSet<(FunctionId, LocalId)>` est écrit
par `escape::owned_stack` et lu par `handle_decl` comme un pur « ne dépose pas de
`StackDtor` pour ce local ». C'est un `Withheld` sous un autre nom, dans une
table de programme clavetée sur des ids — la forme contre laquelle CLAUDE.md met
en garde.

L'ironie est que le fait voisin a été corrigé de la bonne manière dans le même
travail : `AllocEscape` est passé d'une déduction sur la forme à un **stamp sur
le nœud**, précisément parce qu'un ensemble clé sur des ids perd son entrée dès
qu'une passe recopie le sous-arbre. `dtor_elided_containers` est le même fait,
écrit par la même passe, laissé sous l'ancienne forme.

R-09 interdit `LocalId` dans le kernel, donc la cible n'est pas `ReleaseLedger` :
c'est un champ sur `HirLocal` (ou sur le `StackAlloc`), lu par `handle_decl`.

---

### 0.0.24. Résidus du chantier « provenance » (branche `fix/ownership-provenance`) 🟠

Le registre exige désormais une acquisition (`Origin`) avant d'accorder une
libération, et `drop_insertion` la déclare par une seule table
(`drop_insertion/acquisition.rs`). Ce qui reste, dans l'ordre du plan
(`~/.claude/plans/sleepy-chasing-alpaca.md`) :

1. **§0.0.20** — `dtor_elided_containers` → stamp `HirAllocation.owned_graph`
   (`#[serde(default)]`), lu par `handle_decl` comme un
   `withhold(local, Withheld::FrameReclaims)`.
2. **§40** — replier l'émission de `field_reclaim` dans la marche de
   `drop_insertion` (`handle_field_store.rs`), sur le registre de la fonction ;
   l'éligibilité (`FieldPlan`) reste un fait de programme. Supprimer la rangée
   de `checks_schedule.rs`, `EXPECTED_ORDER`, le variant `Transform`. Dans
   l'intervalle `field_reclaim::ledger::Accounting::record` origine ses
   générations en `Held`.
3. **Runtime** — `alloc_stats.rs` : ensemble des allocations vivantes +
   pierres tombales ; un free répété ⇒ `abort` avec message, un free étranger
   ⇒ compteur `foreign_frees=` dans `report()`.
4. **Corpus équilibré** — test `alloc_balance_corpus` sur les samples marqués
   `// ALLOC_BALANCED` (`allocs == frees`).
5. **Watchdog** `check_release_filed_through_one_door.sh` : `releases.claim(` /
   `.originate(` / `.repoint(` seulement dans `drop_insertion/release.rs` ;
   fixtures `bad_claim`, `bad_originate`, `good` ; ligne CONVENTIONS §11.
6. **Docs / CHANGELOG / version** : `sema/transforms/overview.md` (rangée
   `drop_insertion`, plus de rangée `field_reclaim`), `memory/tiers/dynamic-arrays.md`
   (un résultat d'appel n'est libéré que prouvé), `memory/ownership/escape-analysis.md`,
   entrée `[0.12.1]` **Fixed** + bump.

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

### 0.0.27. Un `match` à bras mixtes est typé `Unit` alors qu'il rend une valeur 🟠

```axle
fn mixed(m : i32) : i32 {
    match m {
        1 => { return 11; }   // ce bras sort
        _ => 22,              // celui-ci rend 22
    }
}
```

`module failed LLVM verification: ret i8` contre une signature `i32`. Sema type
le `match` entier `Unit` — le bras à bloc l'emporte — alors que le second bras
rend bien un `i32`. La queue est donc routée dans le `ret` de la fonction avec
le mauvais type.

Distinct de la forme « tous les bras sortent », corrigée : là il n'y a
réellement aucune valeur, et `tail_expr` le lit maintenant par
`control_flow::expr_diverges`. Ici il y en a une, et c'est le **typage** du
`match` qui est faux : le type doit venir des bras qui rendent quelque chose,
un bras divergent ne contribuant rien (la règle usuelle du type `never`).

Ordre de traitement : le typage d'abord. Une fois `mixed` typé `i32`,
`tail_expr_returns` reste vrai de lui-même et la queue est routée
correctement — aucun changement supplémentaire n'est nécessaire côté stamp.

Ne **pas** contourner en relâchant `expr_diverges` : traiter ce `match` comme
une instruction jette la valeur du bras `_ => 22` et la fonction sort par le
bas (`unreachable`). Une erreur de build bruyante deviendrait un mauvais
résultat silencieux — mesuré : `mixed(5)` rendait 22 « par chance » seul, et
faisait diverger le plancher d'optimisation dès qu'une autre fonction
l'accompagnait (`opt_floor_equivalence`, `-O0` ≠ `-O1`).

Garde-fou à écrire avec le correctif : `mixed` dans
`control_flow/match_statement_in_tail_position.axle`, qui le mentionne et
l'exclut aujourd'hui.

### 0.0.26. Une boucle `for` perd son arête de sortie : `llvm.assume` posé *dans* le corps 🔴

```axle
fn pick(m : i32) : i32 { match m { 1 | 2 => { return 10; } 7 => { return 70; } _ => { return 0; } } }
fn pick_if(m : i32) : i32 { if (m == 1 || m == 2) { return 10; } if (m == 7) { return 70; } return 0; }
fn mixed(m : i32) : i32 { match m { 1 => { return 11; } _ => 22, } }

fn main() : i32 {
    if (pick(1) != 10) { return 1; }
    if (pick(2) != 10) { return 2; }
    if (pick(7) != 70) { return 3; }
    if (pick(99) != 0) { return 4; }
    for (i of 0..10) { if (pick(i) != pick_if(i)) { return 5; } }
    if (mixed(1) != 11) { return 6; }
    if (mixed(5) != 22) { return 7; }
    return 0;
}
```

Le binaire **boucle indéfiniment**. L'IR de `main` :

```llvm
for.header:
  %loop.i.load = phi i32 [ %loop.i.inc, %if.merge17 ], [ 0, %pick.exit39 ]
  %loop.i.cmp = icmp ult i32 %loop.i.load, 10
  call void @llvm.assume(i1 %loop.i.cmp)      ; ← posé, jamais branché
  switch i32 %loop.i.load, label %match.next1.i [ … ]
…
if.merge17:
  %loop.i.inc = add nuw nsw i32 %loop.i.load, 1
  br label %for.header                         ; ← aucune sortie
```

La comparaison de sortie devient une **assomption**, dans le corps. À
l'itération où `i == 10` elle est fausse : c'est de l'UB, LLVM en conclut que
la sortie est inatteignable et la supprime. Un `assume` d'un fait borné par la
boucle ne vaut qu'à l'entrée ; posé dans l'en-tête il ment sur la dernière
itération.

Réduction : il faut les trois fonctions **et** les gardes des deux côtés de la
boucle (`c3` — sans `mixed` — et `c1` — sans les gardes après la boucle —
tournent toutes deux normalement). Les trois programmes voisins sont dans
`/tmp/.../probe` de la session ; la forme minimale reste à isoler, et c'est le
premier pas ici.

Non reproductible sur 0.12.0 : le programme n'y compile pas — un `match` à
bras-blocs en position finale d'une fonction à valeur y produisait une IR
invalide, ce qui est corrigé depuis. Écrit sans `match`, il tourne
correctement des deux côtés — la forme
`match` à bras-blocs est donc dans le déclencheur, pas forcément dans la cause.

Le garde-fou de `control_flow/match_statement_in_tail_position.axle` écrit ses
comparaisons à la main pour cette raison, et le dit.

### 0.0.23. Un champ `static` de classe ne traverse pas la frontière de crate 🟠

```axle
// crate liba
pub class Flags { pub static RESIZABLE : i32 = 1; }

// crate app
use liba::Flags;
let x : i32 = Flags::RESIZABLE;
// Type mismatch: declared i32, initializer is Flags
```

Le chemin `Flags::RESIZABLE` se résout sur le **type** au lieu du champ : ce que
le crate consommateur reçoit est un `Flags`. Dans le crate déclarant, le même
chemin fonctionne, donc le champ existe et c'est la table d'export qui ne le
porte pas.

Conséquence pratique : une constante publiée reste un `pub const` global, et le
champ `static` — dont l'intérêt est justement de rendre le préfixe
`WINDOW_RESIZABLE` inutile — ne sert qu'à l'intérieur d'un crate. smalt écrit
les deux pour cette raison, et le dit dans ses doc-comments.

Voisin : un champ `static` en position de motif est lu comme un motif de variante
(`E0001` — « a variant pattern matches an enum, but the scrutinee has type
`i32` »), donc une table `match` doit garder ses `const` de fichier.

---

### 0.0.10. Un gestionnaire `catch` qui rend `void` sans diverger laisse la liaison non initialisée 🟢

`expr catch e { … }` en position de valeur se désucre en un bloc à temporaire :
`{ let __catch_tmp : T; try { __catch_tmp = … } catch { __catch_tmp = … }; __catch_tmp }`.
`finalize_handler` (`hir_builder/expr/ctrl/catch_expr.rs`) accepte une queue de
gestionnaire typée `void` — c'est ce qui laisse passer `catch e { exit(101); }`,
la graphie légitime : un tel gestionnaire ne rend rien **et ne revient pas**.

Mais la divergence n'est pas prouvée. Au lowering, `exit` est une fonction
stdlib ordinaire et l'analyse de terminaison tourne bien plus tard. Donc

```axle
let p : Port = new Port(-1) catch e { print("recovering
"); };
p.close();
```

construit, tourne, et `p` tient ce que le slot contenait — non initialisé. Ça
n'a rien cassé au corpus parce que le `close()` d'un handle nul ne fait rien,
mais la liaison est fausse.

Deux issues : demander la divergence au site (il faudrait un fait de
terminaison disponible au lowering — il ne l'est pas), ou déplacer la
vérification dans un `hir_checks` tardif, après `termination`, qui refuse une
queue `void` non divergente avec le message `catch_expr_no_value` qui existe
déjà.

**La seconde ne suffit pas telle quelle, et c'est le premier obstacle réel.**
`axle_hir::control_flow::block_terminates` — le prédicat partagé, déjà utilisé
par `hir_checks::flow::reachable_return` — ne voit que `return` / `throw` /
`break` / `continue` et les branchements dont toutes les branches terminent. Il
ne voit pas `exit(101)` : côté sema c'est un appel ordinaire. Un contrôle tardif
bâti dessus refuserait donc la graphie **légitime** que l'acceptation actuelle
existe pour couvrir.

Ce qui manque est un fait *« ne rend jamais la main »* visible de sema. La
moitié basse existe déjà : `runtime_attrs.rs` porte une table `noreturn: true`
côté codegen (`__axle_exit`, `__axle_panic_msg`, `__axle_unhandled_exception`),
mais clavetée sur le **symbole ABI runtime**, pas sur la fonction Axle. L'ordre
est donc : (1) un fait `noreturn` sur `HirFunction`, alimenté par les métadonnées
stdlib (`#[serde(default)]`, comme `returns_fresh_alloc`) ; (2) `block_terminates`
qui le consulte pour un appel en position d'instruction ; (3) alors seulement le
contrôle tardif. Sans (1) et (2), (3) casse `catch e { exit(101); }`.

À noter aussi : le lowering assigne le temp **même** pour une queue `Unit`
(`assign_tmp` est inconditionnel), donc la liaison reçoit une valeur `Unit` dans
un slot typé `T`. Retirer cette assignation sans le diagnostic échange une
valeur fausse contre une lecture non initialisée — pas une amélioration ; les
deux moitiés vont ensemble.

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


---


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

## §37 — Résidus d'un balayage des fiches `bugs/` et `codegen-bugs/` 🟡

Constats remontés par le balayage des fiches, avec leur site cité. **Seul §36
ci-dessus a été reproduit à la main** ; les six suivants portent la repro du
balayage et demandent chacun leur propre échantillon avant d'être attaqués.

- **Sur-alignement en arène** — une classe portant un champ `f64x4`, promue en
  arène : `-O0`/`-O1` correct, `-O2`/`-O3` SIGSEGV.
  `alloc/arena_alloc.rs:77` borne l'alignement à 16 pendant que le store garde
  `align 32`.
- **`obj?.field` sur un champ de type nullable inverse la branche** — `-O0` rend
  3, `-O2` rend 7. `load_abi_attrs.rs:135-138` pèle le `Nullable` pour
  `SafeField` sans condition, donc un champ déclaré `Leaf | null` reçoit
  `!nonnull` / `!dereferenceable`.
- **`super(...)` avale l'exception du constructeur de base** — aucun E0005 au
  site. `SuperCall` est invisible au graphe d'appel partagé
  (`axle_hir_facts/src/call/from_hir.rs` n'a pas de `visit_stmt`) et au contrôle
  de non-silence (`exception_check.rs:82-117` n'a pas de bras `SuperCall`),
  alors que `HirSuperCall::base_ctor` est déjà résolu.
- **Réassigner un paramètre `own` fuit chaque valeur remplacée** —
  `local_reclaim.rs:64-72` ne balaie que `f.locals`, jamais les paramètres.
- **L'escape rend un pointeur vers une frame morte** — `reassign_source`
  (`collector/mod.rs:206-215`) ne pèle pas `Field` alors que ses deux
  helpers frères le font ; `q = c.child; return q;` promeut le conteneur sur la
  pile et retourne dedans.
- **`getUnchecked(arr, 100000)` sur un `i32[3]`** compile proprement et lit hors
  bornes ; et les patterns `const bool` au niveau module ne sont pas prouvés
  exhaustifs alors que ceux locaux à une fonction le sont.
- **`build.rs:777` du stdlib fait `wrapping_add(1)`** là où sema fait
  `saturating_add(1)` pour les discriminants d'enum, les deux commentaires
  affirmant encore le pas-de-deux.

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
