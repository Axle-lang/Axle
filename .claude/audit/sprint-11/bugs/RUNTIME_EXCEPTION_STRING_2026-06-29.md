# Bugs — Runtime exception/string/FFI

**Date:** 2026-06-29

**Lens:** BUG HUNT sur la surface runtime *unwind d'exception + string + FFI* de `crates/axle_runtime/src/` (modules `exception/{mod,native_throw,slot,registry,panic}.rs`, `marshal.rs`, `marshal/exception.rs`, `ffi.rs`, et les chemins de transfert cross-thread `thread.rs` / `coro/{consume,types,offload}.rs` / `coro_scheduler.rs`). On chasse : allocation/free de l'objet exception (leak sur caught/uncaught), unwind ne libérant pas les allocs in-flight, propriété des buffers string à travers FFI (double-free / leak / null), hypothèses UTF-8, overflow longueur/capacité, off-by-one concat/copy, **panic remontant à travers le C-ABI**, null-checks manquants sur les entrées FFI. Mémoire-only, aucune édition, citations `fichier:ligne`, `(à confirmer)` quand non exécuté.

---

## Résumé

La surface string/FFI est **remarquablement durcie** : header de longueur protégé contre l'overflow (`alloc_string_uninit` `marshal.rs:122-124`), `checked_add` + plafond `isize::MAX` sur le concat (`ffi.rs:379-388`), clamp des longueurs négatives (`ffi.rs:372-375`), rejet de NUL interne sur les trois constructeurs « propres » (`from_rust`/`from_bytes`/`build`), OOM string transformée en exception catchable, et un soin explicite à éviter l'unwind FFI dans `raise` via `unwrap_or_default` (`marshal/exception.rs:114-117`). Le modèle de propriété est simple (pas de `Drop` sur `AxleString`, un seul allocateur `alloc_string`, un seul libérateur `axle_string_free` qui adresse le header). Le slot d'exception thread-local et le bridge native-throw sont cohérents, avec snapshot/restash corrects pour le transfert cross-machine.

**Le trou principal est paradoxal** : les fonctions qui existent pour *signaler* les erreurs et *aborter* propre — `axle_native_throw`, `axle_unhandled_exception`, `axle_panic_msg/_oob`, l'OOM frame — appellent toutes `eprintln!`, une macro qui **panique** si l'écriture sur stderr échoue (`"failed printing to stderr"`). Or ces fonctions sont `extern "C"` et **non gardées** par `catch_unwind`. Le profil `release` du workspace est `panic = "abort"` (`Cargo.toml:135`), ce qui rend l'écart *défini mais incorrect* en release (un throw catchable devient un abort sur stderr cassé) ; mais le profil **dev/debug** garde le défaut `unwind` — et le corpus `cargo test -p axle_cli --test integration` tourne en debug : là, `eprintln!` qui panique **remonte à travers la frontière `extern "C"` = UB** (exactement ce que CONV-023 proscrit). C'est le `.unwrap()` caché de cette surface.

Verdict : **1 finding S2 confirmé** (panic `eprintln!` sur la frontière FFI, multi-sites), **1 finding S2 `(à confirmer)`** (re-throw cross-thread d'une exception heap par pointeur brut — UAF si l'objet vit dans l'arène du worker), **5 findings S3** (leak sur `cancel` d'un `Future<string>` résolu, double-raise clobber sur `from_rust/from_bytes`, corruption `from_utf8_lossy` + NUL non rejeté dans `concat`, message d'exception silencieusement effacé sur NUL interne, commentaire `decode_byte_len` qui sur-vend sa protection). Aucun double-free runtime-side trouvé : le seul axe double-free réel est sema↔codegen, déjà couvert par un audit distinct (voir §Doublons).

---

## Findings

### S2-1 — `eprintln!` est un panic caché sur la frontière `extern "C"` (unwind UB en dev, abort-sur-throw en release)

**Sites** (tous `extern "C"` `#[no_mangle]`, aucun `catch_unwind`) :
- `crates/axle_runtime/src/exception/native_throw.rs:55-59` — diagnostic de classe non enregistrée, sur le **chemin de throw vivant** (le programme continue après).
- `crates/axle_runtime/src/exception/native_throw.rs:80` — miroir verbeux (`AXLE_VERBOSE`), idem chemin vivant.
- `crates/axle_runtime/src/exception/panic.rs:29,33` — `axle_unhandled_exception` (terminal).
- `crates/axle_runtime/src/exception/panic.rs:78` — `axle_panic_msg` (terminal).
- `crates/axle_runtime/src/exception/panic.rs:93` — `axle_panic_oob` (terminal).
- `crates/axle_runtime/src/thread.rs:307` — OOM frame coroutine/spawn (suivi d'`abort`).

**Mécanique.** `eprintln!` se développe en `std::io::_eprint(...)` qui fait `stderr().write_fmt(...).unwrap_or_else(|e| panic!("failed printing to stderr: {e}"))`. Si stderr est cassé (`prog 2>&-`, pipe dont le lecteur est mort → `EPIPE`), la macro **panique**. Ces fonctions sont la frontière C-ABI que le binaire Axle compilé appelle.

- **Profil dev/debug** (`Cargo.toml` n'override pas `panic` hors `release`/`release-lsp` → défaut `unwind`) : le panic **remonte à travers `extern "C"`** → comportement indéfini. Le `libaxle_runtime.a` linké dans un programme Axle de test est construit en debug ; le corpus compile-and-run (`cargo test -p axle_cli --test integration`) est exactement ce chemin. `(à confirmer)` que le binaire test linke bien le runtime debug, mais c'est le défaut cargo.
- **Profil release** (`Cargo.toml:135` `panic = "abort"`) : pas d'UB, mais un `eprintln!` qui panique dans `axle_native_throw` (lignes 55/80, chemin **catchable**) **aborte tout le process** au lieu de laisser le `catch` utilisateur s'exécuter. Un programme qui a redirigé stderr vers un pipe fermé et lève une exception *rattrapable* crash dur. Régression de robustesse.

**Aggravant cohérence.** L'auteur *sait* que le panic-sur-FFI est UB : `marshal/exception.rs:114-115` documente explicitement « *a panic here would unwind across the `extern "C"` boundary (UB)* » et utilise `unwrap_or_default()` au lieu de `.expect`. Le même soin n'a pas été appliqué à `eprintln!`, dont le panic est invisible à la lecture. C'est la faille classique « le danger qu'on a nommé ailleurs revient par une macro ».

**Sévérité.** S2 : UB conditionnel (dev) / crash-sur-throw (release), déclenché par un état d'environnement réaliste (stderr fermé) mais pas par une entrée arbitraire. Les sites *terminaux* (`panic.rs`) sont moins graves (on partait pour `exit(1)`/`abort`) ; les sites `native_throw.rs:55,80` sont les dangereux (chemin vivant).

**Fix proposé (mémoire-only, non appliqué).** Remplacer chaque `eprintln!` de cette surface par un write best-effort qui ignore l'erreur, p. ex. `let _ = writeln!(std::io::stderr(), …);` (l'`Err` est avalé, jamais de panic), ou un helper `runtime_diag(args)` centralisé dans `exception/` qui encapsule le `let _ = stderr().write_all(...)`. Aligne le comportement sur la note `unwrap_or_default` déjà présente dans `raise`.

---

### S2-2 — Re-throw cross-thread d'une exception heap par pointeur brut : UAF si l'objet vit dans l'arène du worker `(à confirmer)`

**Lieu.** `crates/axle_runtime/src/thread.rs:257-262` (`axle_thread_await`) et `crates/axle_runtime/src/coro/consume.rs:47-52` (`try_consume`), branche `native_message == None` :
```rust
match &exc.native_message {
    Some(bytes) => crate::exception::restash_native(bytes, exc.class_id),
    None => crate::exception::__axle_throw(exc.ptr, exc.class_id),  // ← ptr brut
}
```
`StashedException::ptr` (`coro/types.rs:46-58`) est le pointeur de l'objet thrown ; le commentaire affirme « *a user heap exception is independently owned and outlives the throw→catch window* » et `Send` est justifié par « *`ptr` is only dereferenced on the heap-exception path, where the object is independently owned* » (`types.rs:60-65`).

**Le doute.** Pour un `TaskEntry::Thread` (OS thread via `axle_thread_spawn`), l'objet a été alloué **sur le thread worker**. La garantie « independently owned, outlives » ne tient que si l'objet n'est **pas** dans l'arène thread-local du worker : à la fin du worker, son arène est libérée (`axle_arena_free_all` au teardown du thread, modèle 4-tiers). Si l'analyse d'échappement sema peut router un `throw new MyError(...)` vers le tier arène (parce qu'il « ne s'échappe pas » du point de vue intra-fonction d'un `async`/`spawn`), alors `exc.ptr` est **dangling** au moment où le joiner le re-`__axle_throw` → UAF, puis le `catch e : X { e.message }` lit de la bump-space libérée.

Le runtime lui-même signale le risque parallèle : `native_throw.rs:99-104` porte une TRIPWIRE explicite sur les champs `ArenaRef<T>` d'une exception qui « dangle past this point » après reset d'arène. Le même raisonnement s'applique à l'**objet exception entier** quand il traverse une frontière de thread, pas seulement à un de ses champs.

**Statut.** `(à confirmer)` — dépend entièrement de la garantie sema : *un objet thrown est-il toujours promu heap/shared (jamais arène) ?* Si oui (escape analysis traite tout throw comme un échappement → tier heap), S2-2 est neutralisé et devient une note de contrat. Si l'arène reste atteignable pour un objet thrown intra-`spawn`, c'est un S1 UAF. À trancher avec `@architect`/escape analysis ; non vérifiable runtime-side seul.

**Fix proposé (si confirmé).** Symétriser le traitement : snapshotter **aussi** l'objet heap (copie profonde ou promotion shared/refcount au point de capture `coro_scheduler.rs:72-88 capture_pending`), ou interdire en sema l'allocation arène d'un objet susceptible d'être thrown hors d'un thread/coroutine. La voie minimale : forcer le tier shared (refcount, process-wide) pour tout type apparaissant dans un `throw` atteignable depuis un `spawn`/`async`.

---

### S3-1 — Leak du buffer string sur `axle_future_cancel` d'un `Future<string>` déjà résolu

**Lieu.** `crates/axle_runtime/src/coro/consume.rs:163-191`.

`axle_future_cancel` retire l'entrée puis ne libère le frame **que** pour `TaskEntry::Coro` (`:183-190`). Pour une entrée `TaskEntry::Done { result, exception }`, `removed` matche `Done`, le `if let Some(TaskEntry::Coro(c))` échoue, et l'entrée est simplement *droppée*. Or `StashedException` n'a pas de `Drop` et `result: i64` est une valeur — donc **rien ne libère un pointeur de string possédé porté par `result`**.

Un `Future<string>` qui s'est résolu (entrée devenue `Done` via `coro_scheduler.rs:339 insert_done(id, r, None)` où `r` = `AxleString::into_raw_i64()`, `marshal.rs:245-250`) puis que l'utilisateur **annule** au lieu d'`await` → le buffer `[ i64 len | bytes | NUL ]` n'est jamais rendu à un consommateur qui le libérerait via `axle_string_free` → **fuite** (memory-safe, pas de dangle). La doc de `cancel` dit « *a `Done` marker is a plain payload* » (`:182`) — précisément l'hypothèse fausse quand le payload est un pointeur possédé.

**Statut.** `(à confirmer)` que (a) un `Future<string>` stocke bien un pointeur possédé dans `Done.result`, et (b) `cancel` après résolution est atteignable depuis la surface langage. Direction sûre (fuite, jamais double-free). S3.

**Fix proposé.** Dans `axle_future_cancel`, traiter `TaskEntry::Done` comme l'`await` consommateur le ferait pour le tier string : soit interdire `cancel` sur un `Done` (no-op documenté + le laisser consommable), soit, si le type résolu est string, libérer `result` via `axle_string_free`. Nécessite que le runtime sache si `result` est un pointeur possédé — info que seul codegen a → plus probablement gérer côté codegen (descripteur), donc note de contrat.

---

### S3-2 — Double-raise clobber sur `from_rust`/`from_bytes` quand `empty()` re-OOM

**Lieu.** `crates/axle_runtime/src/marshal.rs:166-179` (`from_rust`), `:188-201` (`from_bytes`), via `:152-154` (`empty`).

Sur NUL interne, les deux constructeurs lèvent `IllegalArgumentException` puis `return Self::empty()`. Or `empty()` → `from_rust(String::new())` → `alloc_string(b"")` (`:152-153`) qui, **sur OOM**, lève `IllegalStateException` (`marshal.rs:81-86`) — **clobbant** l'`IllegalArgumentException` que l'appelant s'apprêtait à rattraper. Le `catch e : IllegalArgumentException` ne fire plus.

C'est exactement le scénario que `build` (`:221-230`) prend soin d'éviter : « *routing through `empty()` (which allocates) could fail and raise a second OOM, clobbering the exception the caller will catch* ». L'asymétrie : `build` retourne le sentinel null directement ; `from_rust`/`from_bytes` repassent par `empty()`.

**Statut.** Allouer 9 octets (`HEADER + 0 + NUL`) n'OOM quasi jamais → impact pratique nul, mais incohérence réelle avec la précaution de `build`. S3.

**Fix proposé.** Faire retourner à `from_rust`/`from_bytes` le sentinel `Self { ptr: null }` directement sur la branche NUL (comme `build`), sans repasser par `empty()`.

---

### S3-3 — `axle_string_concat` : `from_utf8_lossy` corrompt les payloads non-UTF-8 et n'applique pas le rejet de NUL interne

**Lieu.** `crates/axle_runtime/src/ffi.rs:353-398`, spécifiquement `:397` `String::from_utf8_lossy(&result).into_owned()`, et `write_string_struct` `:327-349` (`alloc_string` sans contrôle NUL).

Deux écarts par rapport au contrat des constructeurs « propres » :
1. **Corruption sous invalidité UTF-8.** `as_str` (`marshal.rs:257-282`) admet explicitement que les payloads Axle peuvent être *invalides UTF-8* (il renvoie le préfixe valide). Concaténer deux strings dont l'une porte des octets non-UTF-8 passe par `from_utf8_lossy` → chaque séquence mal formée devient `U+FFFD` (3 octets) → **le contenu binaire est altéré et la longueur change**. Un round-trip `a + b` ne préserve pas les octets. Data-corruption, memory-safe.
2. **NUL interne non rejeté.** `write_string_struct` → `alloc_string(&bytes)` n'appelle aucun `contains('\0')`, contrairement à `from_rust`/`from_bytes`/`build`. Une string portant un NUL interne (autorisé par la représentation length-prefixed) concaténée produit un buffer dont la vue C-string (`printf %s`, libc) tronque silencieusement. Incohérence de contrat.

**Statut.** S3 (correction, pas de mémoire). `(à confirmer)` que des strings non-UTF-8 / à NUL interne sont productibles côté langage (lecture binaire de fichier/socket → bytes). Si oui, `concat` les abîme.

**Fix proposé.** Concaténer sans `from_utf8_lossy` : `result` est déjà les octets exacts → utiliser un constructeur byte-exact (`AxleString::from_bytes`-style ou un `write_string_struct` qui copie `result` verbatim) et appliquer le même rejet/échappement de NUL que les autres constructeurs, ou documenter explicitement que `concat` est byte-préservant et NUL-permissif (et alors masquer la vue C-string). Choisir **une** politique NUL unique pour toute la surface string.

---

### S3-4 — `raise` efface silencieusement classe/message sur NUL interne

**Lieu.** `crates/axle_runtime/src/marshal/exception.rs:116-117`.
```rust
let class_c = CString::new(class).unwrap_or_default();   // NUL interne → CString vide
let msg_c   = CString::new(message).unwrap_or_default(); // NUL interne → CString vide
```
`CString::new` échoue sur tout NUL interne ; `unwrap_or_default()` donne alors une `CString` **vide**. Conséquences :
- `class` avec NUL interne → nom de classe vide → `registry::id_for_name("")` miss → `NO_CLASS_ID` → l'exception **échappe à tous les `catch`** et part en `axle_unhandled_exception` (`native_throw.rs:46-64`). Une exception destinée à être rattrapée devient non-rattrapable.
- `message` avec NUL interne → message vide dans le `catch e { e.message }`.

Le choix `unwrap_or_default` (vs `.expect`) est **correct** pour éviter l'unwind FFI (S2-1) ; mais l'effacement silencieux du message/classe est une perte d'information de diagnostic. En pratique les classes (`exception_name::*`) sont des `&'static str` constants sans NUL, donc seul `message` (souvent dérivé d'entrées) est concerné.

**Statut.** S3, memory-safe. `(à confirmer)` qu'un message d'exception runtime peut contenir un NUL (p. ex. message construit depuis des octets bruts).

**Fix proposé.** Avant le `CString::new`, remplacer/échapper les NUL internes (ou tronquer au premier NUL avec un suffixe `…`), de sorte que la classe et un message non vide survivent toujours. À tout le moins, garder la classe intacte (jamais de NUL dans les constantes) en ne dégradant que le message.

---

### S3-5 — Le commentaire de `decode_byte_len` sur-vend sa protection (OOB toujours possible sur header corrompu)

**Lieu.** `crates/axle_runtime/src/marshal.rs:342-353`, consommé par `as_str` `:257-282` et `as_bytes` `:289-297` (et `len` `:301-309`).

`decode_byte_len` clamp la longueur à `isize::MAX` et le commentaire (`:344-348`) affirme : « *a corrupt header can never widen a downstream `slice::from_raw_parts` into undefined behaviour* ». C'est **partiellement vrai et trompeur** : le clamp à `isize::MAX` empêche seulement l'UB *intrinsèque* de `from_raw_parts` (qui exige `len ≤ isize::MAX`). Il **n'empêche pas** un header corrompu portant, disons, `1_000_000_000` (< `isize::MAX`) sur une allocation de 10 octets de produire un slice d'1 Go → **lecture hors-bornes** dans `as_str`/`as_bytes`. La protection réelle est bien plus faible que ce que le commentaire suggère.

C'est inhérent au design length-prefixed (la confiance dans le header) et non introduit ici ; mais le commentaire endort le lecteur. Aucun header corrompu ne devrait survenir dans un programme bien formé.

**Statut.** S3 (robustesse/doc). Pas un bug actif tant que les headers sont intègres, mais le filet de sécurité annoncé n'existe pas.

**Fix proposé.** Reformuler le commentaire (« borne l'UB de `from_raw_parts`, ne garantit pas l'in-bounds vis-à-vis de l'allocation réelle »), ou — si une vraie défense est voulue — il faudrait stocker la capacité réelle et croiser, ce qui sort du périmètre du header 8-octets actuel. A minima : honnêteté du commentaire (CONV-029).

---

## Doublons

- **Double-free / UAF sema↔codegen sur strings FFI possédées** — entièrement traité par `.claude/audit/sprint-11/contract/CONTRACT_FFI_STRING_OWNERSHIP_2026-06-29.md` (S1 `let u = s; return u;`, retour enveloppé `Ternary`/`Match`/`NullCoalesce`). **Non répété ici** : ce sont des trous de la *passe sema* `ffi_string_ownership` et du site de free *codegen* `cleanup_chain.rs`, pas du runtime. Le runtime-side (`axle_string_free` `marshal.rs:384-399`) est correct et inconditionnel par design — il *fait confiance* au flag sema ; aucune logique de double-free n'y réside.
- **OOM arène / refcount / saturation** — couvert par `.claude/audit/sprint-11/bugs/RUNTIME_ARENA_REFCOUNT_2026-06-29.md`. Le présent audit ne touche `arena`/`refcount` que par leur cohérence avec le tier exception (S2-2, angle distinct : durée de vie cross-thread de l'objet thrown, pas la mécanique d'alloc/free de l'arène).
- **Contrat `may_throw` / propagation d'effet** — `contract/CONTRACT_EFFECTS_MAY_THROW_2026-06-29.md` couvre la décision sema ; ici on regarde uniquement l'**exécution** du throw (slot, placeholder, restash), pas l'analyse d'effet.

Aucune des 7 findings ci-dessus n'apparaît dans les audits existants (vérifié : aucun ne cite `eprintln!`, `from_utf8_lossy`, `axle_future_cancel` Done-leak, ni le double-raise `empty()`).

---

## Synthèse priorisée

| Prio | ID | Sévérité | Lieu | Essence | Direction de correctif |
|---|---|---|---|---|---|
| 1 | S2-1 | 🟠 panic/UB sur FFI | `exception/native_throw.rs:55,80` · `panic.rs:29,33,78,93` · `thread.rs:307` | `eprintln!` panique sur stderr cassé → unwind à travers `extern "C"` (dev, UB) / abort-sur-throw (release) | remplacer par `let _ = writeln!(stderr(), …)` best-effort (helper centralisé), aligner sur la note `unwrap_or_default` de `raise` |
| 2 | S2-2 | 🟠 UAF potentiel `(à confirmer)` | `thread.rs:257-262` · `coro/consume.rs:47-52` ↔ `coro/types.rs:46-65` | re-throw cross-thread d'une exception heap par `ptr` brut ; dangle si l'objet vit dans l'arène du worker | garantir le tier shared/heap (jamais arène) pour tout type thrown atteignable depuis `spawn`/`async`, ou snapshot/promotion au point de capture |
| 3 | S3-1 | 🟡 leak | `coro/consume.rs:163-191` | `cancel` d'un `Future<string>` résolu droppe `Done.result` sans `axle_string_free` | libérer/refuser le payload possédé d'un `Done` à l'annulation (probable descripteur codegen) |
| 4 | S3-2 | 🟡 clobber d'exception | `marshal.rs:166-179,188-201` via `:152-154` | `empty()` peut re-OOM et écraser l'`IllegalArgumentException` du NUL | retourner le sentinel null directement (comme `build` `:221-230`) |
| 5 | S3-3 | 🟡 corruption/contrat | `ffi.rs:353-398` (`:397`) · `:327-349` | `concat` altère les octets non-UTF-8 (`from_utf8_lossy`) et n'applique pas le rejet de NUL | concat byte-préservant + politique NUL unique sur toute la surface string |
| 6 | S3-4 | 🟡 perte de diagnostic | `marshal/exception.rs:116-117` | NUL interne → classe/message d'exception silencieusement vidés (classe vide ⇒ non-rattrapable) | échapper/tronquer les NUL avant `CString::new`, préserver la classe + un message non vide |
| 7 | S3-5 | 🟡 doc/robustesse | `marshal.rs:342-353` | commentaire de `decode_byte_len` sur-vend la protection ; OOB reste possible sur header corrompu < `isize::MAX` | reformuler le commentaire (CONV-029) ou stocker/croiser la capacité réelle |

**Note de cohérence.** La surface est globalement solide : un seul allocateur, un seul libérateur header-aware, pas de `Drop` ambigu, overflow-guards et clamps présents, snapshot/restash cross-machine corrects, et une conscience explicite du danger d'unwind FFI (`marshal/exception.rs:114-115`). Le défaut dominant (S2-1) est précisément que cette conscience n'a pas été étendue à `eprintln!`, dont le panic est invisible — le filet posé sur `raise` ne couvre pas les 7 sites de diagnostic stderr. Avant tout correctif S2-1, un sample compile-and-run lançant un programme avec `2>&-` qui lève une exception rattrapable transformerait l'`(à confirmer)` dev-unwind en vert/rouge mesuré ; un binaire test debug rendrait l'UB visible (abort/SIGILL vs catch réussi).
