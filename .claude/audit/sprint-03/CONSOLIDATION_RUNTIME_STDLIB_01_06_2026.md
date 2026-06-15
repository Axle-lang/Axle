# Consolidation `axle_runtime` / `axle_stdlib` — audit, architecture cible, plan algorithmique

> **⚠️ Substantiellement LANDÉ (vérifié 2026-06-15) — document conservé pour
> son architecture cible, pas comme worklist.** Les étapes E0–E7, E11 et la
> logique IO d'E9/E10 sont faites : ABI runtime renommée
> (`axle_thread_spawn`/`_await`, `axle_spawn_args_{alloc,free}`,
> `live_task_count`), `exception_name` hissé dans `axle_common::lang`,
> façades `System`/`Random`/`Math` qui délèguent (plus de `native fn` ni de
> champ `handle`), alias d'import courts (`MODULE_PATH_ALIASES`),
> `ffi/libc/fs.axle`, IO migré en Axle (`native/io/{file,streams,buffered,
> scanner,path}.rs` supprimés ; ne reste qu'`async_io.rs`), et les trois
> watchdogs `check_{facade_delegates,single_libc_binding,no_vestigial_handle}.sh`.
> Deltas de mécanisme : `invalid_handle_for` dédupliqué dans
> `handles.rs::diag` (pas un nouveau `native/diagnostics.rs`) ; les constantes
> libc repliées dans `ffi/libc/fs.axle` (pas de `constants.axle`/`string.axle`
> séparés).
>
> **Seul reliquat réel** : le split CONV-018 de `axle/io/io.axle` (726 lignes,
> 9 classes en un fichier → `io/streams/`, `io/buffered/`, `io/scanner.axle`)
> — suivi dans `.claude/roadmap/remaining.md` §10.1. Les optionnels dédup
> (`HandleOps<T>`, `Registry<V>`, split module diagnostics) y figurent aussi.
> Les follow-ups explicitement différés en §7.3 (text/datetime/collections)
> sont couverts par la migration native→Axle (roadmap §3).
>
> ---
>
> **Statut** : document de conception. Aucune implémentation dans ce livrable.
> **Périmètre** : `crates/axle_runtime`, `crates/axle_stdlib`, `crates/axle_stdlib_macros`,
> et les points de contact ABI dans `axle_common::abi` / `axle_hir::stdlib_metadata`.
> **Contrainte cadre** : *aucune feature langage nouvelle*. On consolide l'existant.
> Les primitives nécessaires à la migration IO (type `ptr`, bloc `unsafe`, `@link_name`,
> `byteAt`) **existent déjà** (Phase 0 livrée : voir `tests/samples/compile_pass/ffi/`).
> **Invariant dur** : tous les `tests/samples/compile_pass/**` restent verts avec le même
> `EXPECTED_EXIT`, tous les `compile_fail/**` restent rouges avec le même code d'erreur,
> `cargo test --workspace` reste vert à chaque étape. Aucune régression mémoire/pointeur.

---

## §0 — Méthode et sources lues

### 0.1 Code lu intégralement

**Runtime** : `src/{lib,thread,mutex,marshal,ffi,refcount,memory,arena,exception}.rs`,
`native/{console,lang}.rs`, `axle/{console,lang}.axle`, `build.rs`.

**Stdlib — surface Axle** : `axle/prelude.toml`, `axle/io/{io,path}.axle`,
`axle/concurrent/concurrent.axle`, `axle/system/{system,process,env,sysinfo,cli,log}.axle`,
`axle/numeric/{math,random}.axle`, `axle/text/{text,boxing,...}.axle`, `axle/core/util.axle`,
`axle/net/net.axle`, `axle/ffi/libc/{mem,math}.axle`, `axle/ffi/README.md`,
`axle/collections/collections.axle`.

**Stdlib — natif Rust** : `native/{mod,handles,errors}.rs`, `native/core/mod.rs`,
`native/io/{file,streams,buffered}.rs`, `native/concurrent/atomics.rs`, échantillons des
groupes `net`, `system`, `text`.

**ABI / mangling** : `axle_common/src/abi/{symbol,stdlib_symbol,runtime_symbol}.rs`,
`axle_hir/src/stdlib_metadata/mod.rs` (`exception_class_name`),
`axle_sema/src/hir_builder/tables.rs` (`module_aliases`).

**Conventions** : `.claude/rules/CONVENTIONS.md` (CONV-001…036), `.claude/rules/core.md`,
`.claude/docs/overview/{crate-layout,pipeline,philosophy}.md`, `.claude/docs/stdlib/**`,
`.claude/docs/runtime/**`, `tools/check_file_lengths.sh`.

**Audits antérieurs** (réutilisés, non recopiés) : l'audit de migration stdlib
(retiré comme substantiellement landé — la classification A/B/C/D des modules vit
désormais dans `.claude/roadmap/remaining.md` §3.3) et l'audit sprint-02
async/multithread/IO (git history).

### 0.2 Fait structurant n°1 — le mangling FFI ne dépend que du *stem*

`axle_common::abi::stdlib_symbol::module_stem()` prend **le dernier segment** du chemin de
module (`rsplit('/')`). Conséquence opérationnelle vérifiée :

- `numeric/math.axle` → chemin `std/numeric/math` → stem `math` → `__axle_stdlib_math_*`.
- `system/process.axle` → chemin `std/system/process` → stem `process` → `__axle_stdlib_process_*`.

Donc **le dossier de regroupement (`numeric/`, `system/`, `text/`, `core/`) est purement
cosmétique côté ABI**. Renommer/déplacer un dossier sans changer le **nom de fichier** ne
change **aucun symbole**. À l'inverse, **scinder un fichier multi-classes change le stem**
(donc tous les symboles natifs liés) — c'est le seul cas qui force un renommage natif en
cascade. Ce fait pilote tout le §2.6 et le §3.1.

### 0.3 Fait structurant n°2 — frontière migrable / irréductible

L'audit `STDLIB_MIGRATION` classait déjà chaque module (A : migration triviale ; B : gated 1
feature ; C : gated ≥2 ; D : doit rester natif). Pour **ce** ticket, le périmètre demandé est
**IO / flux / threading**. La frontière retenue, justifiée au §3.2 :

- **IO / flux** (`io/*`) : *migrable* sur libc (`open`/`read`/`write`/`close`) + `Vec<i8>` Axle.
  Aucune feature manquante (ptr + unsafe livrés).
- **Threading / sync / atomics / channels** (`concurrent/*`) : **restent natifs** (futex,
  intrinsics matérielles, `crossbeam`). Ici la consolidation est : *renommer* l'ABI trompeuse,
  *réduire* la surface native au strict OS, *amincir* les wrappers OO en glue Axle.

---

## §1 — Synthèse exécutive

### 1.1 Diagnostic en une phrase

> Le **runtime** est propre (9 modules strictement OS/primitives). La **stdlib** souffre de
> trois dérives systématiques : (a) **double surface** C-style/Java recopiée à la main pour
> chaque utilitaire, (b) **bruit FFI** (`handles::with*` × 169, `.unwrap_or(d)` × ~100), (c)
> **nommage et chemins incohérents** (3 conventions de préfixe libc, `handle` vestigial sur les
> façades statiques, imports à 3-4 segments). L'IO est mûr pour migrer sur libc ; le threading
> doit rester natif mais être renommé et aminci.

### 1.2 Tableau priorisé

| Prio | Thème | Item | Effort | Bénéfice |
|---|---|---|---|---|
| **P0** | Nommage ABI | Renommer `axle_spawn_i64`/`axle_await_i64`/`axle_raw_*` (suffixe trompeur) | S | Lisibilité, pré-requis IO async |
| **P0** | Doublon | Unifier `invalid_handle_for` (2 copies) + les 3 conventions libc | S | SSOT |
| **P0** | Responsabilité | Sortir `exception_class_name` de `axle_hir` → `axle_common` | S | Découple runtime↔HIR |
| **P0** | Sûreté | Thunk spawn : libérer l'args struct en chemin *panic-safe* | M | Fuite mémoire sur exception |
| **P1** | Desync | Single-sourcer les façades statiques (`Math`/`System`/`Random`/boxing) | M | Supprime ~300 lignes recopiées |
| **P1** | Doublon | Helpers `register/with` typés par classe + dédup `.unwrap_or` | M | Supprime le bruit shim |
| **P1** | Imports | Chemins courts via `module_aliases` (zéro churn ABI) | S | Ergonomie utilisateur |
| **P1** | Layout | Façades statiques sans `handle` vestigial (forme `Console`) | S | Cohérence layout |
| **P2** | Migration | IO/flux → Axle sur libc (`io/streams/`, `io/buffered/`) | L | HIR voit les corps → opti |
| **P2** | Découpe | Scinder `io.axle` (10 classes) + amincir `native/` | M | CONV-017/018 |
| **P2** | Sûreté | Tag de génération debug sur handles (anti-UAF) | M | Filet anti-bug compilateur |
| **P3** | Syntaxe | Simplifier les `match`/`if-return` natifs (let-else, expr-tail) | S | Lisibilité |

---

## §2 — Audit détaillé des problèmes

### 2.1 Nommage trompeur ou ambigu

#### 2.1.1 ABI runtime : le suffixe `_i64` ment

`crates/axle_runtime/src/thread.rs:79,127` + `axle_common/src/abi/symbol.rs:161,163` :

```rust
pub const SPAWN_I64: &str = "axle_spawn_i64";
pub const AWAIT_I64: &str = "axle_await_i64";
```

Le `_i64` se lit comme un **suffixe de surcharge typée** — exactement la forme de `axle_printf_d`
/ `axle_printf_ld` qui, eux, *sont* des overloads. Or ici `i64` est l'**ABI uniforme du
handle/résultat**, pas une variante de type. C'est un faux ami documenté dans l'audit sprint-02
§1.6. Renommage proposé :

| Actuel | Cible | Raison |
|---|---|---|
| `axle_spawn_i64` | `axle_thread_spawn` | domaine `thread_`, pas de pseudo-type |
| `axle_await_i64` | `axle_thread_await` | idem |
| `axle_raw_alloc` / `axle_raw_free` | `axle_spawn_args_alloc` / `_free` | "raw" trop générique ; ces fns allouent *spécifiquement* l'args-struct du spawn |
| `outstanding()` (thread.rs:171) | `live_task_count()` | "outstanding" vague ; c'est le nombre de handles vivants |

Doublon de constante à résoudre : `SPAWN = "__axle_spawn"` (symbol.rs:26) **coexiste** avec
`SPAWN_I64 = "axle_spawn_i64"` (symbol.rs:161) — deux constantes pour un concept proche, on ne
sait pas laquelle est vivante. À documenter ou fusionner.

#### 2.1.2 Bindings libc : trois conventions de préfixe pour un seul concept

| Fichier | Forme | Exemple |
|---|---|---|
| `axle/ffi/libc/mem.axle` | `libc_*` | `libc_malloc`, `libc_free` |
| `axle/ffi/libc/math.axle` | `libm_*` | `libm_sqrt`, `libm_sin` |
| `axle/numeric/math.axle` | `__libm_*` | `__libm_sqrt` *(re-déclaré, cf. §2.3.1)* |
| `axle_runtime/axle/console.axle` | `libc_*` | `libc_puts`, `libc_fputs` |

La convention de l'audit (§7.4 de `STDLIB_MIGRATION`) impose : **nom nu dans `ffi/libc/`**,
préfixe `__libc_` **uniquement** quand le binding est ré-exporté hors du module. Aucune des
quatre n'applique cela. Règle cible unique (§3.3) : dans `ffi/libc/*` les bindings sont nommés
`<lib>_<symbole>` (`libc_malloc`, `libm_sqrt`) de façon homogène, et **personne ne re-déclare**
un binding déjà offert par `ffi/libc/`.

#### 2.1.3 Asymétrie / ambiguïté `absExactI32`

`axle/numeric/math.axle:76` : `absExactI32` (lève `ArithmeticException` sur `i32::MIN`). Deux
problèmes : « Exact » ne dit pas « lève en cas d'overflow » (préférer `absCheckedI32` ou
`absI32OrThrow`), et il n'existe **pas** de `absExactI64` (asymétrie : `i64::MIN` overflle
pareillement sur `-x`). Décision : renommer + ajouter la variante 64 bits pour la symétrie.

#### 2.1.4 Nommage des structs natifs incohérent

`native/io/*.rs` + `native/net/*.rs` mélangent trois formes pour le « wrapper d'état d'un
handle » :

- paire `XHandle(Mutex<XState>)` + `XState { … }` : `FileInputStreamHandle`/`FileInputStreamState`,
  `ByteArrayInputStreamHandle`/`ByteArrayInputState`, `HttpRequestHandle`/`HttpRequestState`, …
- struct nue : `BufferedReader`, `BufferedWriter`, `PrintWriter`, `File`, `Socket`, `ServerSocket`.

Convention cible : un seul motif. La forme nue avec `Mutex` interne (ou non) selon la mutabilité,
nommée d'après la classe Axle (`FileInputStream`, pas `FileInputStreamHandle`). Le suffixe
`Handle`/`State` n'apporte rien : le handle *est* le pointeur (cf. `handles.rs`).

#### 2.1.5 Modélisation incohérente des flux dans `net`

`axle/net/net.axle:18,20` : `Socket.getInputStream() : i32` / `getOutputStream() : i32` —
renvoient un **`i32` (fd brut)**, alors que `io` modélise les flux par des **classes**
(`FileInputStream`…). Deux façons de représenter « un flux ». À aligner lors de la migration IO
(le `Socket` devrait rendre un `FileInputStream`-like, pas un fd nu exposé à l'utilisateur).

### 2.2 Desync de convention C-style ↔ Java static class *(point central de la demande)*

Le motif est systématique : **chaque espace utilitaire est offert deux fois** — en fonctions
libres C-style **et** en classe statique Java — les deux surfaces étant **recopiées à la main**.

| Module | Fonctions libres | Classe statique | Verdict |
|---|---|---|---|
| `numeric/math.axle` | `pi()`, `sqrt()`, `absI32()`… (~45) | `class Math { fn sqrt(){return sqrt();} … }` (~45 délégations) | Recopie 1:1 |
| `system/system.axle` | `now()`, `osName()`… (~13) | `class System { native fn now() … }` (~13 re-déclarations) | Recopie 1:1 |
| `numeric/random.axle` | `nextI32()`, `seed()`… (~7) | `class Random { native fn nextI32() … }` (~7) | Recopie 1:1 |

Application de la constitution : **CONV-010/011/012** tranche par « *qui est le sujet de
l'action ?* ». Pour `Math.sqrt(x)` il n'y a **pas de sujet** : c'est une fonction pure. La forme
canonique est donc la **fonction libre** ; la classe n'est qu'une **façade de dispatch** pour le
style `Math.sqrt`. Le problème n'est pas qu'elle existe — c'est qu'elle est **dupliquée à la
main** : ajouter `Math.clamp` impose d'éditer deux endroits, et un oubli crée une divergence
silencieuse de surface.

`numeric/math.axle` est le seul à *déléguer* (méthode → fn libre même-fichier) ; `system` et
`random` **re-déclarent** des `native fn` indépendantes pointant vers le même symbole FFI : deux
contrats pour une implémentation.

#### Layout vestigial sur les façades statiques

`Math`, `System`, `Random`, et les boxing `Integer`/`Long`/`Double`/`Boolean`
(`axle/text/boxing.axle`) déclarent tous `handle : i64` **alors qu'ils sont sans état**. La forme
canonique d'une classe statique est `runtime/console.axle::Console` : **zéro champ, tout en
`static fn`**. Le `handle` vestigial sur les façades est un marqueur de layout inutile et
trompeur (il suggère un état d'instance qui n'existe pas).

#### Surface de parsing dupliquée (deux idiomes pour la même opération)

| `std/text` (fn libre) | `std/text/boxing` (classe) | Même opération |
|---|---|---|
| `parseI32(s)` | `Integer.parseInt(s)` | int parse |
| `parseI64(s)` | `Long.parseLong(s)` | long parse |
| `parseF64(s)` | `Double.parseDouble(s)` | double parse |
| `parseBool(s)` | `Boolean.parseBool(s)` | bool parse |

Deux noms (`parseI32` vs `parseInt`) pour un résultat identique. Décision : **un canonique**
(la classe boxing, conventionnelle TS/Java), l'autre **délègue** (la fn libre appelle
`Integer.parseInt`) ou est retirée du prélude.

### 2.3 Doublons (à remplacer par des helpers / SSOT)

#### 2.3.1 Bindings libm re-déclarés

`axle/ffi/libc/math.axle` expose déjà `libm_sqrt`/`libm_sin`/… ; `axle/numeric/math.axle`
**re-déclare** le même jeu sous `__libm_sqrt`/`__libm_sin`/… (~24 bindings). Le second devrait
faire `use std::ffi::libc::math::libm_sqrt;` et appeler `libm_sqrt(x)` directement. Doublon pur.

#### 2.3.2 `invalid_handle_for` en double

`native/errors.rs:39` (`msg::invalid_handle_for`) **et** `native/handles.rs:40`
(`diag::invalid_handle_for`) : corps **identique** `format!("invalid {} handle", class)`.
Un seul home (§3.3).

#### 2.3.3 Famille `handles::with*` — 169 sites, bruit visuel massif

Décompte réel (`grep` sur `native/`) :

```
105  handles::with
 27  handles::with_or_raise
 27  handles::with_locked
  4  handles::with_mut
  3  handles::with_string
  2  handles::with_some_or_raise
  1  handles::with_or_default
```

+ le suffixe `.unwrap_or(default)` recopié à ~100 sites (`handles::with::<T,R>(h, |a| …).unwrap_or(0)`).
La variété est en partie intrinsèque au pont FFI (chaque méthode décline un type `T` différent),
mais elle se réduit par : (a) la **migration IO** (supprime les shims), (b) un **wrapper typé par
classe** (§3.4) qui fixe `T` une fois et collapse la répétition de `handles::with::<File, …>`.

#### 2.3.4 Doublons hérités confirmés (audit sprint-02, toujours présents)

- **D-4** : `axle_raw_alloc/free` (thread.rs) vs l'allocateur heap interne — deux APIs heap
  parallèles, à documenter/unifier.
- **D-5** : `Mutex<HashMap<i64, JoinHandle>>` (thread.rs `TASKS`) et la registry par-clé de
  `mutex.rs` — même motif « table process-globale id→valeur sous mutex », non factorisé.
- **D-7** : `marshal::raise(class,msg)` / `AxleException::raise(class,msg)` / factories typées —
  deux chemins (générique + typé) pour lever une exception.

### 2.4 Violations de responsabilité

#### 2.4.1 `exception_class_name` dans `axle_hir` (L1), consommé par L3

`axle_hir/src/stdlib_metadata/mod.rs:46` héberge des `pub const &str`
(`IO_EXCEPTION = "std/lang::IOException"`, …). Ils sont importés par `axle_runtime/src/thread.rs`,
`exception.rs`, et ~15 shims `native/*.rs`. Le `Cargo.toml` de `axle_stdlib` documente d'ailleurs
la dépendance `axle_hir` *uniquement pour ces constantes*. C'est la violation V4 de l'audit
sprint-03 : le runtime/stdlib (L3) atteint le **domaine HIR** (L1) pour de simples chaînes. Or la
constitution (R-04) place déjà toutes les chaînes ABI partagées dans **`axle_common`**. Ces noms
de classes d'exception y ont leur place naturelle (`axle_common::lang::exception_name::*`),
supprimant le couplage runtime→hir.

#### 2.4.2 `errors.rs` porte deux responsabilités

`native/errors.rs` mélange (a) un enum `AxleError`/`AxleResult` `thiserror` *interne Rust* et
(b) `mod msg { … }` qui héberge des **chaînes d'exception utilisateur**. Ce sont deux sujets :
le typage d'erreur Rust-interne ≠ les messages user-facing. À scinder (§3.3).

#### 2.4.3 Allowlist de longueur trop large

`tools/check_file_lengths.sh` exempte **tout** `crates/axle_stdlib/native/` via un seul motif
joker. Conséquence : `native/text/text.rs` (508 lignes) et `native/system/process.rs` (466) sont
exemptés du cap 450 **sans justification individuelle**, contournant l'intention de CONV-017. La
migration en supprime la majorité ; en attendant, l'exemption joker masque des fichiers
réellement trop longs.

### 2.5 Fichiers trop longs (CONV-017, ≤ 450 lignes prod)

| Fichier | Lignes prod | Statut | Action |
|---|---|---|---|
| `axle_runtime/src/arena.rs` | 682 | allowlisté (cohésif) | scinder par tier (bump / free-list / big-alloc) — *optionnel* |
| `axle_runtime/src/exception.rs` | 462 | allowlisté | OK (machine à états cohérente) |
| `native/text/text.rs` | 508 | exempté (joker) | migrer → `text/string_ops.axle` |
| `native/system/process.rs` | 466 | exempté (joker) | scinder argv / cwd / env / spawn |
| `axle/io/io.axle` | 171 / **10 classes** | — | scinder (§3.1) — *thématique* |
| `axle/collections/collections.axle` | 440 | — | proche du cap .axle (cible ≤ 350) |

`io/io.axle` n'est pas trop *long* mais viole **CONV-018 (1 fichier = 1 responsabilité)** :
10 classes (`File`, `BufferedReader/Writer`, `PrintWriter`, `Scanner`, 2 `FileStream`,
2 `ByteArrayStream`) dans un seul fichier. À scinder par thématique-action (§3.1).

### 2.6 Imports trop longs *(demande explicite : paths plus courts)*

#### Le levier (rappel du §0.2)

Le mangling ne dépendant que du **stem (nom de fichier)**, on dispose de deux moyens **sans aucun
churn ABI** :

1. **Alias d'import** (`tables.rs::module_aliases` existe déjà) : `use std::math;` peut résoudre
   vers `std/numeric/math` sans rien déplacer. C'est la voie recommandée : **on garde le
   regroupement thématique sur disque** (organisation), **on expose un chemin court** (ergonomie).
2. **Aplatissement** : déplacer `numeric/math.axle` → `math.axle` garde le stem `math` (le nom de
   fichier ne change pas) donc **aucun symbole ne bouge**. Mais on perd le dossier thématique.

#### Chemins actuels trop profonds → cibles

| Actuel | Cible courte | Stem (inchangé) |
|---|---|---|
| `std::numeric::math` | `std::math` | `math` |
| `std::numeric::random` | `std::random` | `random` |
| `std::system::process` | `std::process` | `process` |
| `std::system::env` / `sysinfo` / `cli` / `log` | `std::env` / `std::sysinfo` / … | resp. |
| `std::text::regex::Pattern` | `std::regex::Pattern` | `regex` |
| `std::text::boxing::Integer` | `std::boxing::Integer` (ou prélude) | `boxing` |
| `std::time::datetime::LocalDateTime` | `std::datetime::LocalDateTime` | `datetime` |
| `std::core::util::Pair` | `std::util::Pair` | `util` |
| `std::io::path::Path` | `std::path::Path` | `path` |

**Recommandation** : voie 1 (alias). On conserve `axle/numeric/`, `axle/system/`, `axle/text/`,
`axle/core/` comme dossiers d'organisation, et on déclare dans le prélude/aliases les chemins
courts. Zéro symbole modifié, zéro test cassé, et le regroupement thématique demandé est
préservé.

#### Le piège à documenter : scinder ≠ aplatir

**Scinder `io/io.axle` en `io/streams/file_input.axle`** crée un **nouveau stem** (`file_input`),
donc change `__axle_stdlib_io_FileInputStream_*` en `__axle_stdlib_file_input_FileInputStream_*` →
les `#[axle_native]` ne matchent plus → erreur de cohérence build. **Donc la découpe IO doit se
faire EN MÊME TEMPS que (a) le renommage natif en cascade, ou — préféré — (b) la migration vers
Axle-pur** (qui supprime le natif, rendant le changement de stem sans objet). Ce couplage est
non-négociable et pilote l'ordre du §5.

### 2.7 Sûreté mémoire / pointeurs / FFI *(demande : aucune merde mémoire)*

Synthèse des points relevés (lecture `handles.rs`, `thread.rs`, + audit sprint-03 §1.4) :

| Réf | Site | Risque | Mitigation cible |
|---|---|---|---|
| **S1** | `handles::with::<T>` (handles.rs:73) | aucun tag type/génération : un bug compilateur → UAF/UB silencieux | tag de génération `(gen<<48)\|idx` vérifié en `debug_assertions` |
| **S2** | thunk `spawn` (codegen) | `axle_raw_free(args)` émis **après** l'appel : exception dans la cible → struct fuite | libérer dans un chemin *cleanup* atteint même sur unwind |
| **S3** | `with_mut` lock-elision (handles.rs:218) | sain mais fenêtre `threads_spawned()`→`&mut` fragile | encapsuler dans un seul helper privé non réutilisable hors handles |
| **S4** | `THREADS_SPAWNED` sticky (thread.rs:46) | jamais remis à zéro : verrou payé à vie après 1 spawn | documenter + compteur de threads vivants au lieu d'un flag collant |
| **S5** | `ArrayList<f64>.indexOf(NaN)` | `NaN != NaN` → toujours -1 | documenté ; expliciter à la migration |
| **S6** | `Pattern.new` en boucle (regex.rs) | pas de `close()` auto → fuite handle | `close()` déterministe en fin de scope (déjà au plan codegen) |

Aucun de ces points n'introduit de risque *nouveau* ; ils sont préexistants. La règle d'or de la
consolidation : **toute migration IO sur `ptr`/`unsafe` doit conserver les garde-fous** (pas de
déréférencement hors `unsafe`, longueur bornée, `free` apparié exactement une fois). Les checks
sema existants (`hir_checks::*`) et les `tools/check_no_*` restent les filets.

### 2.8 Simplifications syntaxiques *(demande : match{} inutiles, assignment-if)*

**Côté natif Rust** (patterns récurrents dans les shims) :

- `match X { Ok(l) => l, Err(_) => return null_ptr }` → `let-else` :
  `let Ok(l) = X else { return null_ptr };`
- `if cond { return a; } else { return b; }` → expression-tail : `if cond { a } else { b }`
- `handles::with::<T,R>(h, |a| …).unwrap_or(d)` répété → helper `with_or` typé (§3.4).
- les `match with(...) { Some(Ok(v)) => v, Some(Err(e)) => …, None => … }` de `with_or_raise`
  sont déjà bien factorisés — à conserver tels quels.

**Côté Axle** (`numeric/math.axle`) :

- `fn minI32(a,b){ if (a<b){return a;} return b;}` reste lisible ; si la grammaire autorise un
  `if`-expression en position de retour, le réduire — sinon, laisser (pas de feature).
- La double surface fn-libre/classe (§2.2) est la plus grosse simplification : générer la façade
  au lieu de la recopier supprime ~300 lignes redondantes.

---

## §3 — Architecture cible

### 3.1 Arborescence stdlib réorganisée

Principe : **dossiers thématiques sur disque** (organisation, CONV-018) + **chemins courts à
l'import** (alias) + **un `constants.axle` par dossier** pour les magic numbers (CONV-007 côté
langage). La découpe IO est présentée *couplée à la migration* (§5) pour éviter le piège §2.6.

```
crates/axle_stdlib/axle/
├── prelude.toml                 (+ table d'alias de chemins courts)
│
├── ffi/                         ← bindings directs, nommage homogène
│   └── libc/
│       ├── mem.axle             libc_malloc/free/calloc/realloc/memcpy/memset/memmove/memcmp
│       ├── string.axle          libc_strlen/strcmp/strncmp/strtol/strtod
│       ├── math.axle            libm_*  (SOURCE UNIQUE — numeric/math en dépend)
│       ├── fs.axle              ← NOUVEAU (binding pur) : libc_open/close/read/write/lseek/
│       │                          fstat/unlink/mkdir/rmdir/rename/access
│       ├── io_std.axle          ← stdin/stdout/stderr FILE* (déplacé hors console.axle inline)
│       └── constants.axle       O_RDONLY/O_WRONLY/O_CREAT/O_TRUNC/O_APPEND/SEEK_*/F_OK/...
│
├── io/                          ← scindé (couplé migration, cf. §5)
│   ├── file.axle                class File          (sur ffi/libc/fs)
│   ├── streams/
│   │   ├── file_input.axle      class FileInputStream
│   │   ├── file_output.axle     class FileOutputStream
│   │   ├── byte_array_input.axle  class ByteArrayInputStream
│   │   └── byte_array_output.axle class ByteArrayOutputStream
│   ├── buffered/
│   │   ├── buffered_reader.axle class BufferedReader
│   │   ├── buffered_writer.axle class BufferedWriter
│   │   └── print_writer.axle    class PrintWriter
│   ├── scanner.axle             class Scanner   (composé : BufferedReader + boxing.parseInt)
│   └── path.axle                class Path
│
├── concurrent/                  ← natif RÉDUIT ; wrappers OO en glue Axle
│   ├── thread.axle              class Thread        (thin sur axle_thread_spawn)
│   ├── locks.axle               ReentrantLock / ReadWriteLock (sur runtime mutex/rwlock)
│   ├── atomics.axle             AtomicInteger/Long/Boolean (sur intrinsics)
│   ├── channels.axle            UnboundedChannel / BoundedChannel
│   └── sync.axle                CountDownLatch / Semaphore
│
├── math.axle                    ← (alias court std::math) fn libres + façade Math générée
├── random.axle                  ← (alias court std::random)
├── text/                        string_ops / boxing / regex / encoding / ... + constants.axle
├── system/                      system / process / env / sysinfo / cli / log
├── time/                        time / datetime
├── core/                        ascii / bits / checks / util
└── lang/                        lang (cascade exceptions — inchangé)
```

> Note : `math.axle`/`random.axle` peuvent rester sous `numeric/` sur disque (organisation) et
> n'exposer que l'alias court — au choix. L'important est : **filename stable ⇒ stem stable ⇒
> symbole stable**.

### 3.2 Frontière runtime — ce qui migre, ce qui reste natif

Règles de décision (reprises de `STDLIB_MIGRATION` §6.3, qui font autorité) :

1. **Syscall ou primitive runtime ?** → natif. Sinon → Axle.
2. **Logique pure sur bytes/primitifs ?** → Axle.
3. **Crate Rust externe non-trivialement remplaçable** (`regex`, `crossbeam`) → natif isolé.
4. **Primitive ABI string/exception/marshal ?** → runtime.

Application au périmètre demandé :

| Domaine | Décision | Détail |
|---|---|---|
| `io/file`, `io/streams`, `io/buffered`, `io/path`, `io/scanner` | **Axle** | sur `ffi/libc/fs` + `Vec<i8>` ; le natif `native/io/*` disparaît |
| `axle_thread_spawn` / `_await` | **runtime** | spawn/join OS = primitive (R1) |
| mutex / rwlock | **runtime** | futex / SRWLOCK (R1) |
| atomics | **runtime** | intrinsics matérielles (R1) |
| channels | **runtime** | `crossbeam` (R3) |
| `class Thread` / `ReentrantLock` / `AtomicInteger` … | **Axle (glue)** | wrappers OO fins au-dessus des symboles runtime |

Conséquence : la « migration threading » demandée = **renommer l'ABI (§2.1.1) + réduire
`native/concurrent/*` au strict OS + transformer les wrappers OO en glue Axle**, *pas* réécrire
les primitives (qui doivent rester natives, c'est le bon choix d'ingénierie et l'audit le
confirme).

### 3.3 SSOT des chaînes — `errors` centralisé

Réorganisation des chaînes selon la responsabilité :

```
axle_common::lang::exception_name      ← NOUVEAU (déplacé depuis axle_hir)
    IO_EXCEPTION / ILLEGAL_STATE / NO_SUCH_ELEMENT / ...   (pub const &str)

axle_stdlib/native/errors.rs           ← ne garde QUE le typage Rust interne
    enum AxleError { ... } ; type AxleResult<T>

axle_stdlib/native/diagnostics.rs      ← NOUVEAU : messages user-facing (ex-errors::msg + handles::diag)
    fn invalid_handle_for(class) -> String        (source unique — supprime le doublon §2.3.2)
    fn substring_out_of_range(...) -> String
    pub const CHANNEL_CLOSED / STREAM_ALREADY_CLOSED / ...
```

`axle_hir`, `axle_runtime`, `axle_stdlib` importent désormais `axle_common::lang::exception_name`
→ le couplage runtime→hir (§2.4.1) disparaît. C'est l'application exacte de R-04 (chaînes
partagées dans `axle_common`).

### 3.4 Helpers à introduire (dédup)

| Helper | Emplacement | Remplace | Gain |
|---|---|---|---|
| `with_or<T,R>(h, default, f)` | `handles.rs` | les ~100 `with::<T,R>(h,f).unwrap_or(default)` | 1 appel au lieu de 2 |
| `HandleOps<T>` (wrapper typé) | `handles.rs` | la répétition de `::<File, …>` sur 105 sites | fixe `T` une fois |
| `register_locked<T>(v)` | `handles.rs` | `register(Mutex::new(v))` répété | sémantique explicite |
| `diagnostics::invalid_handle_for` | `diagnostics.rs` | les 2 copies (§2.3.2) | SSOT |
| `Registry<V>` générique | `axle_runtime` | `TASKS` + `KEYS` (D-5) | 1 motif table-globale |

`HandleOps<T>` esquisse (illustratif, non normatif) :

```rust
// Fixe T une fois : `HandleOps::<File>::new(h).read(|f| f.exists())`
struct HandleOps<T> { handle: i64, _t: PhantomData<T> }
impl<T: 'static> HandleOps<T> {
    fn read<R>(self, default: R, f: impl FnOnce(&T) -> R) -> R { with_or(self.handle, default, f) }
    fn write<R>(self, default: R, f: impl FnOnce(&mut T) -> R) -> R { with_locked(self.handle, default, f) }
    // ... try_read / try_write renvoyant Result et levant via diagnostics
}
```

### 3.5 Classes-état à introduire / chaînage *(demande : états dans self + appels chaînés)*

- **`StringBuilder` en Axle** (sur `Vec<i8>`) : porte `data: ptr, len, cap` dans `self`,
  méthodes `append*` renvoyant `self` → chaînage `sb.append("a").appendI32(n).build()`. C'est le
  pré-requis n°1 de la migration des parsers texte (déjà cible §3.1 `text/`). Aujourd'hui natif,
  candidat #1 à passer en Axle (état dans `self`, chaînage déjà conventionné).
- **`Vec<i8>`** : `data/len/cap` dans `self`, base de `StringBuilder` et des buffers IO.
- **`PathBuilder`** : les appels chaînés `Path.from(s).parent().join(x).normalize()` existent
  déjà — bon modèle, à conserver/étendre.
- **`ProcessBuilder`** : déjà chaîné (`addArg().setDirectory().start()`) — modèle de référence.

Les chaînes d'appels FFI dupliquées côté natif (`AxleString::from_rust(...)` après chaque
`with(...)`) sont déjà capturées par `with_string` (handles.rs:288) — bon helper, à généraliser.

### 3.6 Levier d'optimisation HIR avant LLVM *(demande explicite)*

Le contrat **CONV-001 « sema décide, codegen transcrit »** impose que toute optimisation soit
*stampée* par une passe `hir_analyses::*` puis *lue* en codegen (jamais re-dérivée). Aucun
changement d'architecture n'est requis — **la migration IO/collections EST le levier** :

- Aujourd'hui `File.readAll()` / `ArrayList.get(i)` / `string.substring(...)` sont des **appels
  FFI opaques** : LLVM ne voit pas le corps, ne peut ni inliner, ni hoister un bounds-check, ni
  promouvoir en arena. (Cf. `STDLIB_MIGRATION` §1.2, §9.)
- Une fois ces opérations **écrites en Axle**, elles traversent les passes existantes
  (`const_fold`, `peephole`, `dce`, `inline_trivial`, `escape::promote_*`, `array_idioms`,
  `uninit_alloc`) → LLVM voit tout. Gains attendus mesurés dans l'audit : `ArrayList.get` en
  boucle ×10-20 (inlining + bounds-hoist), `substring` ×1.5-2 (suppression `strlen`).
- **Action architecturale concrète** : s'assurer que les buffers internes des classes migrées
  (`Vec`, `StringBuilder`) allouent via une **primitive prenant un tag d'allocateur**
  (`heap`/`arena`/`shared`) pour que `escape::promote_arena_allocations` puisse rerouter une
  collection locale vers l'arène. MVP : heap-only ; le tag arène vient ensuite. Cela ne crée pas
  de feature langage : c'est un argument de plus sur la fonction d'allocation interne.

---

## §4 — Plan algorithmique complet (arbre d'appel)

### 4.1 Convention de lecture

Chaque nœud de l'arbre est une fonction **nommée sémantiquement**. Pour les fonctions
structurantes on précise **R** (responsabilité unique), **Pre** (préconditions), **Post**
(postconditions), **Cas** (énumération *exhaustive* des branches — aucune branche `_` muette,
conformément à CONV-003). Convention de nommage retenue (cohérente avec §6.4 de l'audit) :

- `axle_<domaine>_<verbe>` pour les symboles ABI runtime (`axle_thread_spawn`).
- `fs_<verbe>` / `io_<verbe>` pour les fns libres Axle d'IO.
- `<Classe>.<méthode>` pour les méthodes.
- `_<verbe>` (préfixe `_`) pour les helpers privés intra-module.
- `__<verbe>` pour les fns lowered par le compilateur.
- Verbes : `open/close/read/write/seek/flush/probe/decode/encode/resolve/raise/route`.

### 4.2 Arbre d'appel — le pipeline de consolidation (le refactor lui-même)

Le refactor est lui-même une séquence déterministe. Chaque passe est idempotente et vérifiable
par un `cargo build && cargo test` vert.

```
consolidate_runtime_stdlib()
│
├─ pass_rename_runtime_abi()                                  [P0 — §2.1.1]
│   ├─ rename_symbol(SPAWN_I64  → THREAD_SPAWN,  "axle_thread_spawn")
│   ├─ rename_symbol(AWAIT_I64  → THREAD_AWAIT,  "axle_thread_await")
│   ├─ rename_symbol(RAW_ALLOC  → SPAWN_ARGS_ALLOC, "axle_spawn_args_alloc")
│   ├─ rename_symbol(RAW_FREE   → SPAWN_ARGS_FREE,  "axle_spawn_args_free")
│   ├─ rename_fn(thread::outstanding → live_task_count)
│   ├─ keep_transitional_alias(old → new)        // alias #[no_mangle] le temps de migrer codegen
│   ├─ migrate_codegen_callsites()               // expr/dispatcher → nouveaux const ABI
│   └─ drop_transitional_alias()
│       Post: aucun symbole `*_i64` résiduel ; tests concurrency verts.
│
├─ pass_hoist_exception_names_to_common()                     [P0 — §2.4.1]
│   ├─ create_module(axle_common::lang::exception_name)
│   ├─ move_consts(axle_hir::stdlib_metadata::exception_class_name → above)
│   ├─ reexport_for_compat(axle_hir → axle_common)            // transition
│   ├─ rewire_imports(axle_runtime, axle_stdlib/native/*)     // use axle_common::lang::*
│   └─ drop_hir_reexport()
│       Post: axle_stdlib/Cargo.toml ne dépend plus d'axle_hir pour les chaînes.
│
├─ pass_unify_diagnostic_strings()                            [P0 — §2.3.2, §2.4.2]
│   ├─ create_file(native/diagnostics.rs)
│   ├─ move(errors::msg::* → diagnostics::*)
│   ├─ delete(handles::diag::invalid_handle_for)              // doublon
│   ├─ point(handles::* → diagnostics::invalid_handle_for)
│   └─ keep(errors.rs = {AxleError, AxleResult} seulement)
│       Post: une seule définition de chaque message ; errors.rs = typage Rust pur.
│
├─ pass_unify_libc_bindings()                                 [P0 — §2.1.2, §2.3.1]
│   ├─ normalize_prefixes(ffi/libc/* → libc_* | libm_*)       // règle homogène
│   ├─ delete_inline_libm(numeric/math.axle::__libm_*)        // doublon
│   └─ rewire(numeric/math.axle → use std::ffi::libc::math::libm_*)
│       Post: une source de bindings libm ; numeric/math délègue.
│
├─ pass_single_source_static_facades()                        [P1 — §2.2]
│   ├─ for facade in {Math, System, Random, Integer, Long, Double, Boolean}:
│   │    ├─ remove_field(facade.handle)                       // layout vestigial
│   │    ├─ ensure_facade_delegates_to_free_fns(facade)       // méthode → fn libre même-fichier
│   │    └─ assert_facade_shape_matches(Console)              // forme canonique : static, sans champ
│   ├─ deduplicate_parse_surface()                            // text::parseI32 délègue → Integer.parseInt
│   └─ rename(absExactI32 → absCheckedI32) + add(absCheckedI64)
│       Post: surface façade single-sourcée ; ~300 lignes recopiées supprimées.
│
├─ pass_introduce_handle_helpers()                            [P1 — §2.3.3, §3.4]
│   ├─ add(handles::with_or)                                  // collapse `.unwrap_or(d)`
│   ├─ add(handles::register_locked)
│   ├─ add(handles::HandleOps<T>)                             // fixe T une fois
│   ├─ add(runtime::Registry<V>)                              // factorise TASKS + KEYS (D-5)
│   └─ migrate_shim_callsites()                               // par groupe, build vert entre chaque
│       Post: bruit `with::<T,…>.unwrap_or` résorbé.
│
├─ pass_shorten_import_paths()                                [P1 — §2.6]
│   ├─ add_path_aliases(prelude.toml | tables::module_aliases)
│   │    std::math→std/numeric/math ; std::process→std/system/process ; std::regex→...
│   ├─ assert_zero_symbol_change()                            // stem inchangé : aucun mangling bouge
│   └─ update_docs(.claude/docs/stdlib/**)                    // CONV-035
│       Post: chemins courts disponibles ; anciens chemins toujours valides.
│
├─ pass_simplify_native_syntax()                              [P3 — §2.8]
│   ├─ rewrite(match Ok/Err → let-else)
│   ├─ rewrite(if-return-else → expr-tail)
│   └─ run(cargo clippy --workspace -- -D warnings)
│
└─ pass_migrate_io_to_axle()                                  [P2 — §4.3, couplé découpe §2.6]
    ├─ add(ffi/libc/fs.axle + constants.axle)
    ├─ migrate_file()       → io/file.axle        + delete native/io/file.rs
    ├─ migrate_streams()    → io/streams/*.axle   + delete native/io/streams.rs
    ├─ migrate_buffered()   → io/buffered/*.axle  + delete native/io/buffered.rs
    ├─ migrate_scanner()    → io/scanner.axle     (composé) + delete native/io/scanner.rs
    ├─ migrate_path()       → io/path.axle        + delete native/io/path.rs
    └─ shrink_native_allowlist()                  // retirer le joker native/ devenu inutile
        Post: io entièrement Axle ; HIR voit les corps (§3.6) ; samples io verts.
```

### 4.3 Arbre d'appel cible — IO en Axle sur libc

Objectif : chaque opération de fichier descend vers `ffi/libc/fs` via des **fns libres `fs_*`**
(le sujet est le *fichier produit*, pas un contexte → fn libre, CONV-011), et chaque classe
(`File`, flux, buffers) est une fine couche OO au-dessus. **Tous les cas d'erreur OS sont
énumérés et routés** vers une exception typée — jamais de retour silencieux non documenté.

```
File.readAll() : string throws IOException
└─ fs_read_whole(path : string) : string throws IOException
   ├─ _open_for_read(path) : i32 throws IOException
   │    fd = libc_open(toCString(path), O_RDONLY, 0)
   │    Cas fd >= 0            → retourne fd
   │    Cas fd < 0, errno=ENOENT  → throw FileNotFoundException(diag.no_such_file(path))
   │    Cas fd < 0, errno=EACCES  → throw IOException(diag.permission_denied(path))
   │    Cas fd < 0, errno=EISDIR  → throw IOException(diag.is_a_directory(path))
   │    Cas fd < 0, autre errno   → throw IOException(diag.open_failed(path, errno))
   │
   ├─ _read_all_into(fd, sb : StringBuilder) : void throws IOException
   │    loop:
   │      n = libc_read(fd, buf.ptr, BUF_CHUNK)        // unsafe { } borné
   │      Cas n > 0   → sb.appendBytes(buf, n) ; continue
   │      Cas n == 0  → break                          // EOF propre
   │      Cas n < 0, errno=EINTR  → continue            // réessaie (interruption signal)
   │      Cas n < 0, autre errno  → _close_quietly(fd) ; throw IOException(diag.read_failed(errno))
   │
   └─ _close_checked(fd) : void throws IOException
        rc = libc_close(fd)
        Cas rc == 0 → ok
        Cas rc != 0 → throw IOException(diag.close_failed(errno))

File.writeAll(content) : void throws IOException
└─ fs_write_whole(path, content, append : boolean) : void throws IOException
   ├─ _open_for_write(path, append) : i32 throws IOException
   │    flags = O_WRONLY | O_CREAT | (append ? O_APPEND : O_TRUNC)
   │    fd = libc_open(toCString(path), flags, MODE_0644)
   │    Cas fd >= 0            → fd
   │    Cas fd < 0, EACCES     → throw IOException(diag.permission_denied(path))
   │    Cas fd < 0, EISDIR     → throw IOException(diag.is_a_directory(path))
   │    Cas fd < 0, ENOSPC     → throw IOException(diag.no_space(path))
   │    Cas fd < 0, autre      → throw IOException(diag.open_failed(path, errno))
   │
   ├─ _write_all_from(fd, bytes : Slice) : void throws IOException
   │    written = 0
   │    loop while written < bytes.len:
   │      n = libc_write(fd, bytes.ptr + written, bytes.len - written)   // unsafe
   │      Cas n > 0   → written += n
   │      Cas n < 0, EINTR  → continue
   │      Cas n < 0, autre  → _close_quietly(fd) ; throw IOException(diag.write_failed(errno))
   │    // boucle obligatoire : un write partiel n'est PAS une erreur
   │
   └─ _close_checked(fd)              // cf. ci-dessus

File.exists() : boolean                    // prédicat silencieux (jamais d'exception)
└─ fs_exists(path) : boolean
     Cas libc_access(toCString(path), F_OK) == 0  → true
     Cas _ → false

File.length() : i64 throws IOException
└─ fs_size(path) : i64 throws IOException
   └─ _stat_field(path, STAT_SIZE_OFFSET)
        rc = libc_stat(toCString(path), statbuf.ptr)          // statbuf = i8[STAT_SIZE]
        Cas rc == 0 → lire le champ taille à STAT_SIZE_OFFSET   // unsafe lecture bornée
        Cas rc != 0, ENOENT → throw FileNotFoundException(...)
        Cas rc != 0, autre  → throw IOException(diag.stat_failed(path, errno))

File.delete() : void throws IOException
└─ fs_unlink(path) : void throws IOException
     rc = libc_unlink(toCString(path))
     Cas rc == 0  → ok
     Cas ENOENT   → throw FileNotFoundException(...)
     Cas EACCES   → throw IOException(diag.permission_denied(path))
     Cas autre    → throw IOException(diag.unlink_failed(path, errno))

File.close() : void throws IOException
└─ no-op  // File ne possède aucun fd (path wrapper) ; satisfait le contrat Closeable

──────────────────────────────────────────────────────────────────────────────
FileInputStream — possède un fd ouvert
constructor(path)  → this.fd = _open_for_read(path)  [stocké dans self]
   readAll()        → _read_all_into(self.fd, sb)
   readChunk(maxN)  → _read_up_to(self.fd, maxN)
                       Cas n>0 → string(buf,n) ; Cas n==0 → "" (EOF) ; Cas EINTR → retry ; Cas autre → throw
   available()      → borne supérieure (taille restante) ; silencieux (0 si inconnu)
   close()          → _close_idempotent(self.fd)   // marque self.fd = -1 après close (idempotence)

FileOutputStream
constructor(path, append) → self.fd = _open_for_write(path, append)
   write(content)   → _write_all_from(self.fd, content.bytes())
   flush()          → fs_fsync_optional(self.fd)   // best-effort ; pas d'exception si non supporté
   close()          → _flush_then_close(self.fd)   // flush AVANT close ; close idempotent

BufferedReader — possède un FileInputStream + buffer de ligne
constructor(input : FileInputStream) → vole input.fd ; self.line_buf = new Vec<i8>()
   readLine() : string throws IOException
   └─ _fill_until_newline_or_eof(self) : void throws IOException
        loop:
          si self.line_buf contient '\n' → découpe la ligne, strip '\r?\n', retourne
          n = _read_chunk_into(self.fd, self.line_buf)
          Cas n>0 → continue ; Cas EOF → retourne le reliquat (ou "" si vide) ; Cas err → throw
   readAll()  → _read_all_into(self.fd, sb)
   close()    → _close_idempotent(self.fd)

Scanner — COMPOSÉ (pas de natif propre)
   nextLine()  → self.reader.readLine()
   nextI32()   → boxing::Integer.parseInt(self.reader.readLine().trim())
                  // ParseException propagée telle quelle ; IOException de readLine propagée
   nextI64()   → boxing::Long.parseLong(...)
   nextF64()   → boxing::Double.parseDouble(...)
   hasNextLine() → self.reader._peek_has_more()   // silencieux

Path — handle FS, méthodes chaînables (déjà OO ; migre sur ffi/libc/fs)
   from(s)/cwd()/exe() → factories (état dans self.path)
   parent()/join(x)/normalize()/stripExtension() → renvoient un nouveau Path (immutable)
   readText()/writeText()/appendText() → délèguent à fs_read_whole / fs_write_whole
   mkdir()/mkdirs()/delete()/rename()/copy() → fs_mkdir / ... (mêmes énumérations d'errno)
```

Helper transverse explicitement nommé (évite la répétition du décodage errno) :

```
_io_raise_for_errno(op : string, path : string, errno : i32) : void   // ne retourne jamais
   route exhaustive :
     ENOENT → FileNotFoundException     EACCES → IOException(permission)
     EISDIR → IOException(is-dir)        ENOSPC → IOException(no-space)
     EEXIST → IOException(exists)        EINTR  → (jamais ici : géré en amont par retry)
     défaut → IOException(op + errno)    // catch-all NOMMÉ et documenté, pas un `_` muet
```

### 4.4 Arbre d'appel cible — threading / sync (natif réduit + glue Axle)

Le runtime reste **maître** des primitives ; les classes OO sont de la glue.

```
spawn fn(args)                         (built-in langage — inchangé)
└─ codegen émet :
   ├─ args_ptr = axle_spawn_args_alloc(sizeof(ArgsStruct))   // ex-axle_raw_alloc
   ├─ store args dans args_ptr
   ├─ fence AcquireRelease
   └─ handle = axle_thread_spawn(thunk_ptr, args_ptr)        // ex-axle_spawn_i64
      thunk (généré) :
        ├─ unpack args
        ├─ result = catch_unwind(|| target(args))            // [S2] panic-safe
        │     Cas Ok(v)   → widen v en i64
        │     Cas Err(p)  → stash exception thread-local + return 0
        ├─ axle_spawn_args_free(args_ptr, size)              // CLEANUP atteint même sur unwind
        └─ return i64

await fut                              (built-in — inchangé)
└─ axle_thread_await(handle) : i64                            // ex-axle_await_i64
   ├─ jh = TASKS.remove(handle)
   │    Cas Some(jh) → suite
   │    Cas None     → raise IllegalStateException("unknown/already-awaited") ; return 0
   └─ join :
        Cas Ok(v)  → v
        Cas Err(_) → raise IllegalStateException("spawned thread panicked") ; return 0

class Thread (glue Axle au-dessus du primitive)
   start()  → throw UnsupportedOperationException   // Runnable-ABI non câblé (statut inchangé, documenté)
   join()   → axle_thread_await(self.handle)
   getName()/getId()/isAlive() → lectures natives fines

ReentrantLock (glue) → axle_mutex_lock / _unlock / _trylock  (runtime, futex)
ReadWriteLock (glue) → axle_rwlock_*                          (runtime)
AtomicInteger (glue) → __atomic_fetch_add_4 / load / store    (intrinsics ; SeqCst)
UnboundedChannel/BoundedChannel (glue) → axle_channel_*       (runtime, crossbeam)
CountDownLatch / Semaphore (glue) → axle_latch_* / axle_sem_* (runtime, Mutex+Condvar)
```

### 4.5 Arbre d'appel cible — façade statique single-sourcée

Un seul corps, une seule façade qui délègue (au lieu de deux surfaces recopiées) :

```
// SOURCE UNIQUE — la logique vit dans la fn libre
fn sqrt(x : f64) : f64 { return libm_sqrt(x); }     // dans math.axle, use ffi/libc/math

// FAÇADE — délègue, sans champ, forme Console
class Math {                                         // PAS de `handle : i64`
    static fn sqrt(x : f64) : f64 { return sqrt(x); }   // → fn libre même-fichier
    // ... une délégation par fn, jamais une re-déclaration native indépendante
}
```

Règle structurelle : **interdire** la re-déclaration `native fn` dans une façade (cas `System`,
`Random` aujourd'hui). La façade *délègue toujours* à la fn libre canonique. Un watchdog
`check_facade_delegates.sh` peut le mécaniser (refuse un `native fn` dans une classe listée
`[builtin_classes]` dont une fn libre homonyme existe dans le même fichier).

### 4.6 Cas pathologiques couverts (exhaustivité — « jamais d'imprévu »)

| Cas | Détection | Comportement |
|---|---|---|
| `File.readAll` sur fichier absent | `_open_for_read` ENOENT | `FileNotFoundException` (pas de retour vide silencieux) |
| `read` interrompu par signal | `_read_all_into` EINTR | retry (boucle), pas d'erreur |
| `write` partiel (n < len) | `_write_all_from` | boucle jusqu'à complétion (write partiel ≠ erreur) |
| `close` échoue après write | `_close_checked` | `IOException` (l'erreur de flush remonte) |
| double `close` sur un flux | `self.fd == -1` après 1er close | no-op idempotent |
| `Scanner.nextI32` sur ligne non-numérique | `parseInt` | `ParseException` propagée |
| `Scanner.nextI32` sur EOF | `readLine` retourne "" | `ParseException` sur chaîne vide |
| spawn dont la cible lève | thunk `catch_unwind` | exception stashed ; args struct **libérée** (S2) |
| `await` deux fois le même handle | `TASKS.remove` None | `IllegalStateException` (jamais 0 silencieux) |
| handle null passé à un shim | `with*` null-check | `default` ou exception selon la méthode (documenté) |
| `malloc` retourne null (OOM) | vérif `ptr == null` post-alloc | `IllegalStateException` (jamais déréf de null) |
| `toCString` d'une string vide | longueur 0 + NUL | C-string valide `""` |
| chemin avec `\0` interne | (si jamais possible) tronqué au NUL par libc | documenté ; pas d'UB |
| `Path.parent()` à la racine | normalisation | renvoie la racine (pas de panic) |
| collection migrée locale non-échappée | `escape::promote` (HIR) | promue en arène (§3.6) — gain, pas un bug |

Aucune branche `_ =>` muette : tout défaut d'errno passe par `_io_raise_for_errno` (nommé,
documenté). Conformité CONV-003 (exhaustivité) transposée à la logique Axle.

---

## §5 — Plan d'exécution ordonné

Règles dures à **chaque** étape : `cargo build --workspace` + `cargo test --workspace` +
`cargo clippy -- -D warnings` + `cargo fmt --check` verts ; `compile_pass/**` même `EXPECTED_EXIT`,
`compile_fail/**` même code ; une étape ne touche qu'un crate sauf mention « cross-crate »
(commit atomique) ; aucun `unwrap`/`panic` introduit hors tests.

| Étape | Contenu | Crates | Risque | Validation |
|---|---|---|---|---|
| **E0** | `pass_rename_runtime_abi` (alias transitoire) | runtime, common, codegen | faible | concurrency samples verts |
| **E1** | `pass_hoist_exception_names_to_common` | common, hir, runtime, stdlib | faible | build cross-crate vert |
| **E2** | `pass_unify_diagnostic_strings` + `pass_unify_libc_bindings` | stdlib | faible | tests text/math verts |
| **E3** | `pass_single_source_static_facades` | stdlib | moyen | samples math/system/numeric verts |
| **E4** | `pass_introduce_handle_helpers` (migration par groupe) | stdlib, runtime | moyen | build vert entre chaque groupe |
| **E5** | `pass_shorten_import_paths` (alias) | stdlib(prelude), sema(tables) | faible | anciens + nouveaux chemins résolvent |
| **E6** | `pass_simplify_native_syntax` | stdlib | faible | clippy clean |
| **E7** | `add ffi/libc/fs.axle` + `string.axle` (bindings purs, pas de migration) | stdlib | faible | nouveau sample ffi fs vert |
| **E8** | `StringBuilder`/`Vec<i8>` en Axle (pré-requis IO) | stdlib | élevé | suite parallèle aux tests StringBuilder |
| **E9** | `migrate_file` + `migrate_streams` (Axle ; supprime natif ; **change les stems**) | stdlib | élevé | tous `samples/stdlib/io/*` verts |
| **E10** | `migrate_buffered` + `migrate_scanner` + `migrate_path` | stdlib | élevé | idem |
| **E11** | `shrink_native_allowlist` + doc `.claude/docs/{stdlib,runtime}` (CONV-035) | tools, docs | faible | watchdogs verts |

**Ordre justifié** : E0-E6 = consolidation pure, zéro changement de symbole observable (sauf
renommage ABI E0, géré par alias transitoire). E7-E8 posent les fondations (bindings fs +
StringBuilder Axle) **sans rien migrer**. E9-E10 = la migration IO, **seule étape qui change les
stems** — donc menée comme un bloc Axle-pur (le natif disparaît, le changement de stem est sans
objet, cf. §2.6). E11 = nettoyage + doc.

**Filet de sécurité migration** (repris de l'audit, à conserver) : un fichier natif n'est
supprimé qu'**après** que la version Axle passe **tous** les samples du module concerné. Garder
le natif en fallback sous flag `--cfg native_io` tant que la version Axle n'est pas verte.

---

## §6 — Invariants & garde-fous

### 6.1 Tests à préserver (vérité terrain, CONV-034)

- `tests/samples/compile_pass/**` (351 `.axle`) — chaque `EXPECTED_EXIT` inchangé. En particulier
  `compile_pass/stdlib/{io,concurrent,text,numeric,system,collections}/**` couvrent les surfaces
  touchées.
- `tests/samples/compile_fail/**` (127 `.axle`) — chaque code d'erreur inchangé. Les samples
  « code Axle volontairement défectueux attendu en `result.is_failed` » (ownership, bounds,
  exceptions, unsupported) **ne doivent pas devenir verts** : la consolidation ne relâche aucun
  garde-fou sema.
- `tests/samples/compile_pass/ffi/**` — valident `ptr`/`unsafe`/`@link_name`/`byteAt`. La
  migration IO s'appuie dessus ; ils restent verts.
- Tests unitaires runtime (`tests/arena_smoke.rs`, `tests/refcount_smoke.rs`) et shims
  (`#[cfg(test)]` dans chaque `native/*.rs`) — conservés.

### 6.2 Watchdogs CI à respecter / étendre

- Conserver : `check_no_unwrap.sh`, `check_no_panic_family.sh`, `check_no_inline_abi_symbol.sh`,
  `check_no_typeid_zero.sh`, `check_layers.sh`, `check_file_lengths.sh`.
- **Resserrer** `check_file_lengths.sh` : remplacer le joker `crates/axle_stdlib/native/` par des
  entrées individuelles justifiées (puis les retirer à mesure que la migration supprime les
  fichiers).
- **Ajouter** (mécanisation des décisions du rapport) :
  - `check_facade_delegates.sh` — interdit un `native fn` dans une classe `[builtin_classes]`
    quand une fn libre homonyme existe (force la délégation, §4.5).
  - `check_single_libc_binding.sh` — interdit un `@link_name` dupliquant un binding déjà déclaré
    dans `ffi/libc/*` (§2.3.1).
  - `check_no_vestigial_handle.sh` — signale un champ `handle : i64` sur une classe sans
    constructeur ni méthode d'instance (façades statiques, §2.2).

### 6.3 Invariants de couche (rappel)

- Après E1, `axle_runtime` et `axle_stdlib` n'importent plus `axle_hir` pour des chaînes (R-04 :
  chaînes partagées → `axle_common`).
- Le runtime reste **strictement OS/primitives** : la migration IO ne déplace **aucune** logique
  *vers* le runtime — elle déplace la logique *hors* du natif stdlib *vers* l'Axle (sens correct,
  R2 : logique pure → Axle).
- CONV-001 (« sema décide, codegen transcrit ») : toute opportunité d'optimisation ouverte par la
  migration (§3.6) se matérialise par un *stamp* `hir_analyses::*`, lu en codegen — jamais
  re-dérivée côté backend.

---

## §7 — Annexes

### 7.1 Renommages (récapitulatif)

| Catégorie | Avant | Après |
|---|---|---|
| ABI symbole | `axle_spawn_i64` | `axle_thread_spawn` |
| ABI symbole | `axle_await_i64` | `axle_thread_await` |
| ABI symbole | `axle_raw_alloc` / `axle_raw_free` | `axle_spawn_args_alloc` / `_free` |
| Fonction | `thread::outstanding` | `thread::live_task_count` |
| Fonction Axle | `absExactI32` | `absCheckedI32` (+ `absCheckedI64`) |
| Module (chemin court) | `std::numeric::math` | `std::math` (alias) |
| Module (chemin court) | `std::system::process` | `std::process` (alias) |
| Module (chemin court) | `std::core::util` | `std::util` (alias) |
| Module (chemin court) | `std::text::regex` | `std::regex` (alias) |
| Const Rust | `axle_hir::…::exception_class_name::*` | `axle_common::lang::exception_name::*` |
| Struct natif | `FileInputStreamHandle`/`State` | `FileInputStream` (forme nue) |

### 7.2 Constantes à centraliser (nouvelles)

| Module | Constantes |
|---|---|
| `axle/ffi/libc/constants.axle` | `O_RDONLY=0`, `O_WRONLY=1`, `O_RDWR=2`, `O_CREAT=64`, `O_TRUNC=512`, `O_APPEND=1024`, `SEEK_SET/CUR/END`, `F_OK=0`, `R_OK/W_OK/X_OK`, `MODE_0644` |
| `axle/io/constants.axle` | `BUF_CHUNK` (taille lecture), `LINE_GROW` |
| `axle_common::lang::exception_name` | `IO_EXCEPTION`, `FILE_NOT_FOUND`, `ILLEGAL_STATE`, `NO_SUCH_ELEMENT`, … (déplacés) |
| `axle/collections/string_builder/constants.axle` | `SB_INITIAL_CAP`, `SB_GROWTH` |

### 7.3 Frontière finale (qui reste natif après ce ticket)

**Reste natif** (justifié R1/R3/R4) : `axle_runtime/src/*` (arena, refcount, mutex, thread,
exception, marshal, ffi, memory, simd_dispatch), `native/concurrent/*` (atomics, locks, threads,
channels, latch), `native/text/regex.rs` (wrap `regex`), `native/handles.rs` (réduit),
`native/errors.rs` (typage Rust), `native/diagnostics.rs` (nouveau), `runtime/native/*`
(console, lang).

**Migre en Axle** (ce ticket) : `native/io/*` (file, streams, buffered, scanner, path) →
`axle/io/**`.

**Migre en Axle** (tickets ultérieurs, hors périmètre, mais débloqué) : `text/*` parsers,
`numeric/random`, `time/datetime`, collections (gated generics — non couvert ici).

### 7.4 Métriques cibles de ce ticket (IO + consolidation)

| Indicateur | Avant | Après (ce ticket) |
|---|---|---|
| Conventions de préfixe libc | 3 | 1 |
| Copies de `invalid_handle_for` | 2 | 1 |
| Bindings libm dupliqués | 2 jeux | 1 jeu |
| Façades statiques recopiées à la main | 3 (≈300 l) | 0 (délégation) |
| Champs `handle` vestigiaux | 7 classes | 0 |
| Dépendance `axle_stdlib`→`axle_hir` (chaînes) | oui | non |
| Fichiers `native/io/*.rs` | 5 (~1 300 l) | 0 (migrés Axle) |
| Classes par fichier `io` | 10 dans 1 fichier | 1 par fichier |
| Joker allowlist `native/` | 1 (masque tout) | 0 |
| Symboles ABI changés par le raccourcissement de chemins | — | **0** (stem inchangé) |

---

*Fin du document.*
