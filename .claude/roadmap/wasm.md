# WebAssembly 🌐

> Un chantier à part, comme [`cleanup.md`](cleanup.md). Les numéros `§N.M` sont des
> **identifiants stables** ; la table qui dit dans quel fichier vit chaque id est dans
> [`README.md`](README.md). Le chapeau de ce chantier est
> [`§334`](tooling.md) (pas de playground, pas de cible wasm) : ici vit le détail de ce qu'il
> faut pour que la cible existe.

*Ce qu'il faut pour que `axle build --target wasm…` produise un module valide. Rien de ce
qui suit n'est câblé : l'état décrit est celui du code au 12 novembre 2026, lu et non
compilé vers wasm.*

---

## Index

| id | titre | coût | ce qui bloque |
|---|---|---|---|
| `§585` | Le runtime refuse tout pointeur de 32 bits : choisir `wasm64` ou `wasm32` | L | tout le reste |
| `§586` | Aucun back-end wasm : ni axe de cible, ni LLVM, ni éditeur de liens | M | §585 |
| `§587` | Le runtime suppose un OS : allocateur, console, horloge, sortie | L | §585, §586 |
| `§588` | Rien ne refuse `spawn`, le réseau ou le TLS en mode limité, avec un diagnostic nommé | L | §587 |
| `§589` | Les `async fn` n'ont pas de boucle d'événements monothread | ? | §588 |
| `§590` | La stdlib embarquée et les feuilles natives inlinées sont construites pour l'hôte seulement | M | §586 |
| `§591` | La logique pure du runtime pourrait s'écrire en Axle, pour réduire la couture OS | M | un test d'une heure |

L'ordre de lecture est l'ordre des dépendances : §585 se tranche avant d'écrire une ligne.

---

## §585 — Le runtime refuse tout pointeur de 32 bits : choisir `wasm64` ou `wasm32` 🟠

C'est le mur que le premier survol avait manqué. `crates/4-runtime/axle_runtime/src/exception/payload.rs`
porte

```rust
#[cfg(not(target_pointer_width = "64"))]
compile_error!("axle_runtime requires a 64-bit (LP64) target");
```

Wasm32 est ILP32 : **le runtime ne compile pas pour lui, par construction**. Tout le layout
suppose 64 bits :

- l'objet d'exception est `{ptr, i32}` aux offsets 0 et 8, verrouillé par des `assert!` sur
  `offset_of!` ;
- le contexte de tâche a des offsets figés (8, 16, 24, 32) dans
  `crates/4-runtime/axle_runtime/src/concurrency/stack/switch/context.rs` ;
- les en-têtes de tableau et de refcount sont des constantes d'`axle_common`
  (`crates/0-base/axle_common/src/limits.rs`, `ARRAY_CAP_OFFSET`, `ARRAY_HEADER_SIZE`…) que le
  compilateur et le runtime lisent des deux côtés ;
- une vingtaine de `offset_of!` répartis entre `axle_common` et le runtime tiennent ce layout.

Le code généré et le runtime doivent s'accorder octet pour octet : passer en 32 bits touche le
compilateur **et** le runtime ensemble.

**Deux voies, à trancher avant tout.**

| Voie | Pour | Contre |
|---|---|---|
| `wasm64` (mémoire 64 bits) | pointeurs à 64 bits : le layout ne change pas | support navigateur récent, **non vérifié** ; la cible Rust est de niveau 3 (`-Zbuild-std`) |
| `wasm32` | la cible que tout navigateur exécute | ABI partagé compilateur/runtime à réécrire : tailles de pointeur, en-têtes, offsets, vtables, `i64` des longueurs |

**Ce qui bloque** : la décision, qui dépend du but (§334 : un playground peut se passer de
wasm côté exécution en compilant sur un serveur).

**Garde** : un test qui compile le runtime pour la cible choisie, et les `offset_of!` rouges sur
l'autre largeur de pointeur tant que la voie n'est pas prise.

---

## §586 — Aucun back-end wasm : ni axe de cible, ni LLVM, ni éditeur de liens 🟡

- **Axes de cible.** `Platform` ne connaît que Windows, macOS et Linux, et `Arch` que x86_64 et
  aarch64 (`crates/0-base/axle_common/src/target.rs`). `wasm32` n'apparaît que dans un commentaire
  de `crates/3-codegen/axle_codegen/src/target.rs`. Le prédicat des ports (`os`, `arch`) devra
  gagner une valeur, et `triple_for` / `axes_of_triple` une ligne.
- **LLVM.** Seuls les back-ends x86 et aarch64 sont initialisés
  (`crates/3-codegen/axle_codegen_kernel/src/target.rs`, autour de `Target::initialize_x86` et
  `initialize_aarch64`). Un triple wasm échouerait en `UnknownTriple`.
- **Éditeur de liens.** LLD est lié dans le compilateur (`lld_shim.cpp`). La bibliothèque LLVM 21
  de la machine contient `liblldWasm.a`, **mais le pilote wasm n'est pas vérifié branché**.
- **Outils Rust.** Aucune cible Rust wasm n'est installée sur la machine de développement : les
  quatre archives (`axle_stdlib`, `axle_runtime`, `axle_tls`, `axle_reactor`) se reconstruisent
  pour wasm avec la recette de `tools/build-libs.sh`.

**Garde** : un échantillon `compile_pass` qui produit un module valide (`wasm-validate`).

---

## §587 — Le runtime suppose un OS : allocateur, console, horloge, sortie 🟡

`axle_runtime` pèse environ 29 500 lignes de production (hors tests ; `axle_reactor` en ajoute 1 250). Où va chaque morceau :

| Morceau | Lignes | Pour wasm |
|---|---|---|
| `concurrency/` | 15 100 | **se coupe** : voir §588 |
| `ffi/` (fichiers, env, temps, stdio) | 5 400 | en partie par WASI : `malloc`, `write`, `exit`, `clock_gettime`, `getenv`, `open` existent dans wasi-libc |
| `mem/` (allocateur à niveaux) | 3 800 | le niveau « énorme » repose sur `mmap`, `mremap`, `madvise` (`mem/heap/memory.rs`, `huge_pages.rs`, `mmap_registry.rs`, `mapping_move.rs`) : à remplacer par `malloc` ; stack, arena, heap et `Shared` dépendent peu de l'OS |
| `exception/` | 1 400 | **passe tel quel** : les exceptions sont un sondage après appel, sans `setjmp`, sans `invoke`, sans dépilement ; le slot thread-local devient une globale en monothread |
| `simd_dispatch/`, `host/` | 1 840 | détection CPU et caches : à neutraliser |
| `profile/` | 970 | à couper |

Les fonctions libc réellement appelées se répartissent en trois familles : ce que wasi-libc
fournit (allocation, fichiers, horloge, `exit`), ce qui se remplace (`mmap` et ses voisins par
`malloc`), et ce qui n'a pas d'équivalent (`sigaction`, `sigaltstack`, `pthread_*`, `futex`,
affinité CPU), qui est le domaine de §588.

**Où** : `crates/4-runtime/axle_runtime/src/mem/heap/`, `ffi/`, `host/`.
**Docs** : `.claude/docs/overview/ports.md` (la couture par cible).

**Garde** : un programme `fn main` qui alloue, écrit sur la console, lit l'horloge, puis sort
par le code d'`exit` demandé.

---

## §588 — Rien ne refuse `spawn`, le réseau ou le TLS en mode limité, avec un diagnostic nommé 🟡

Ce qui n'a pas d'équivalent en wasm :

- **Les tâches empilées (`spawn`).** Elles changent de pile par assembleur propre à chaque
  architecture (`concurrency/stack/switch/` : `x86_64_unix.rs`, `x86_64_win64.rs`,
  `aarch64_aapcs64.rs`, `aarch64_win64.rs`). Axle n'a pas d'`asm`, et wasm n'a pas de
  changement de pile utilisable aujourd'hui. Les piles de tâche reposent aussi sur `mmap`,
  `sigaltstack` et `SIGSEGV` pour détecter un débordement. **Verdict : refusé en mode limité.**
- **Les threads** (`Thread`, `pthread_*`, `futex`, affinité) : refusés, sauf choix de mémoire
  partagée et atomiques, hors périmètre ici.
- **Le réseau et le TLS** : `axle_reactor` repose sur la crate `polling` ; `native/net/` pèse
  environ 6 200 lignes ; `axle_tls` n'a pas de sens sans socket.
- **La stdlib native** (environ 13 500 lignes) : `net/` et `concurrent/` à refuser (8 100
  lignes), `sys/` (3 400) à trier, `text/`, `numeric/` et `system/` (environ 1 600)
  probablement portables.

Le ledger de §334 l'exige : le mode limité refuse par **une liste de diagnostics nommés**, pas
par un échec au lien.

**Garde** : un `compile_fail` par construction refusée.

---

## §589 — Les `async fn` n'ont pas de boucle d'événements monothread 🟡

L'abaissement d'une `async fn` en machine à états est dans sema (`async_lowering`), donc
plausible en wasm. Mais le runtime des coroutines suppose des threads porteurs
(`crates/4-runtime/axle_runtime/src/concurrency/carrier/`, avec un pool, un registre et un
ordonnanceur par thread) et un réacteur d'E/S. Il faudrait une boucle monothread qui reprend les
tâches prêtes, et un réacteur réduit à l'horloge.

**Ce qui bloque** : **je n'ai pas lu le runtime des coroutines**. C'est le plus gros inconnu côté
concurrence. À lire avant d'estimer.

---

## §590 — La stdlib embarquée et les feuilles natives inlinées sont construites pour l'hôte seulement 🟡

- Le compilateur embarque le bitcode de la stdlib, avec le triple et le data layout figés
  (`crates/3-codegen/axle_codegen_kernel/src/link.rs`). Il faut le reconstruire **par cible**.
  C'est le même constat que §204 pour les constructions croisées.
- Les feuilles natives chaudes sont compilées en IR textuel par le `build.rs` du runtime
  (`RUNTIME_NATIVE_IR`) et inlinées en `available_externally`, pour les **builds hôte seulement**.
  En wasm elles disparaîtraient : pas de blocage, une perte de performance à mesurer.

**Dépendances** : §204.

---

## §591 — La logique pure du runtime pourrait s'écrire en Axle, pour réduire la couture OS 🟡

Le précédent existe : la stdlib compte 54 modules `.axle` (environ 18 500 lignes) qui utilisent
déjà `ptr<T>`, des blocs `unsafe` et la FFI, et le runtime a déjà `lang.axle` et `console.axle`
(215 lignes, dans `crates/4-runtime/axle_runtime/axle/`). Du code Axle est compilé par le
compilateur lui-même pour n'importe quel triple : ce qui s'y trouve est portable sans reconstruire
une archive Rust. Il est aussi visible du LTO, là où l'archive du runtime est opaque.

**Ce qui s'y prête** : la logique d'allocation pure (arena bump, recycleur de blocs, en-têtes),
`hash`, `strength_reduce`, `stackfmt`, le formatage.

**Ce qui reste en Rust ou en couture** : le changement de pile (assembleur), les signaux,
`pthread`, `futex`, `mmap`.

**Ce qui est incertain** (non vérifié) :

- **Les atomiques ordonnés.** `.claude/docs/stdlib/concurrent.md` dit que les variantes ordonnées
  « stay native » : le refcount de `Shared` et les verrous en dépendent.
- **L'allocateur de plus bas niveau est circulaire** : du code Axle qui alloue pour fonder
  l'allocateur passerait par les passes d'ownership et de `drop` qui le supposent. Il faudrait un
  mode « sans allocation » vérifié.
- **Les thread-locals** : le slot d'exception en est un, et je ne sais pas si Axle sait en
  déclarer.
- **L'import d'une fonction hôte** (`memory.grow`, `fd_write`) : un équivalent d'`@import` n'est
  pas vérifié.
- **Ne règle pas §585** : les constantes de layout vivent dans `axle_common` et le compilateur.

**Détail de la conversion**, fichier par fichier : [`runtime-conversion.md`](runtime-conversion.md).

**Premier test (environ une heure)** : écrire dans la stdlib un module « arena bump » en Axle pur
(pointeurs et `unsafe`) et noter où le compilateur refuse. Ça mesure si Axle tient pour du code
d'allocation.

---

## Premier test à faire pour l'ensemble

Forcer le triple `wasm64-unknown-unknown` sur `fn main() : i32 { return 0; }` et noter **où ça
casse en premier**. Il remplace l'estimation par une mesure, et il dit si §586 est aussi petit
qu'annoncé.

## Ce qui n'a pas été vérifié

- Qu'aucune compilation vers wasm n'a été essayée ; tout ce qui précède est lu dans le code.
- Le pilote wasm de LLD embarqué.
- Le support navigateur de `wasm64`.
- Le runtime des coroutines (§589).
- La faisabilité d'un allocateur en Axle (§591).
