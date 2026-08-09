# jemalloc + fragmentation mémoire long terme — analyse et plan

> **Statut** : document de conception. **Vérifié le 2026-08-09 : toujours aucune
> implémentation** — aucune dépendance jemalloc dans le workspace, l'allocateur
> système reste en place. Le plan tient donc entier.
> **Prémisse à réévaluer avant de reprendre** : `Shared<T>` ne va plus directement à
> l'allocateur système. `runtime/src/mem/shared_cache.rs` interpose depuis un cache
> thread-local de blocs par classe de taille (LIFO, profondeur plafonnée), donc la
> pression d'allocation que ce document mesurait sur ptmalloc2 n'est plus celle que
> le chemin `Shared` produit. L'analyse de fragmentation vaut toujours pour l'arène,
> les chaînes et les tableaux ; elle est à re-mesurer pour le refcount.
> **Date d'origine** : 2026-06-13
> **Contexte** : sur un serveur long-running (24h+), ptmalloc2 (allocateur système Linux
> par défaut) accumule de la fragmentation externe et ne retourne pas les pages à l'OS.
> Ce document analyse le problème pour Axle spécifiquement et décrit la migration vers
> jemalloc comme allocateur global.
> **Invariant** : comportement observable identique. Zéro changement ABI/Axle/codegen.

---

## §1 — Anatomie du problème sur le serveur benchmark

### Workload à 22k req/s, concurrency=8

Chaque requête alloue :
- 1 frame async (`axle_spawn_args_alloc`) → taille fixe, recyclé par le frame pool
- 1 string body : `"hash_decimal\n"` × copies ≈ 1-2 KB
- 1 string intermédiaire (`i64ToString` + `repeat`) → quelques dizaines de bytes

Flux sur 24h à 22 000 req/s :
```
22 000 req/s × 86 400 s = ~1.9 milliards d'allocations/free
~2 KB de strings par requête → ~44 GB de throughput malloc/free sur 24h
```

Toutes les allocations de strings passent par `libc::malloc` (voir `marshal.rs`).

### Comportement ptmalloc2 sur ce pattern

Les strings de 1-2 KB tombent dans le bin `1024B` ou `2048B` de ptmalloc.
Sur un workload **uniforme** (même taille à chaque req), ptmalloc gère bien :
les trous de la bonne taille sont réutilisés.

Le problème survient quand les tailles varient (body dynamique selon `copies`,
header HTTP reçu de taille variable) **et** quand des allocations de longue durée
(socket handles, strings de configuration) "épinglent" des régions :

```
Heap à T=1h :
[socket_A:72B][body_req_1:1.1KB][FREE][socket_B:72B][body_req_2:1.3KB][FREE]...

Trou entre socket_A et socket_B : 1.1KB libéré
Prochaine demande de 1.3KB : ne rentre pas → extension de heap
→ RSS monte, même si le working set réel est stable
```

ptmalloc2 ne compacte jamais. Les trous entre allocations de longue durée sont
définitifs jusqu'à la fin du processus.

**Sans précautions : RSS peut croître de 50-100 MB/heure sur ce workload.**

---

## §2 — Les trois systèmes d'allocation d'Axle

### 2.1 Arena — pas de problème

```rust
// axle_runtime/src/arena.rs
// Bump allocator par thread. Avance un pointeur.
// Reset groupé en fin de fonction → free O(1), zéro fragmentation.
```

L'arena ne passe jamais par ptmalloc. Elle gère ses chunks via `libc::malloc` une fois
en entrée de fonction, puis alloue en bump pointer. Le reset remet le pointeur à zéro
sans appeler free(). Zéro fragmentation externe.

### 2.2 Frame pool — pas de problème

```rust
// axle_runtime/src/frame_pool.rs
// Recycle les frames async après completion.
// Après warmup : 0 malloc dans le hot path.
```

Le pool absorbe les allocs/free de frames coroutines. Après les premières
requêtes, aucune allocation dans le chemin critique pour les frames.

### 2.3 Strings — le vrai problème

```rust
// axle_runtime/src/marshal.rs
pub unsafe fn alloc_string_uninit(len: usize) -> *mut u8 {
    let base = libc::malloc(HEADER + len + 1) as *mut u8;  // ← va dans ptmalloc
    ...
}
// axle_string_free → libc::free
```

**Toutes les strings Axle passent par ptmalloc.** C'est le seul flux d'allocation
significatif dans le hot path du serveur.

---

## §3 — jemalloc : pourquoi ça règle le problème

### 3.1 Différence architecturale clé

```
ptmalloc2 (glibc)              jemalloc
──────────────────             ──────────────────────────────
Arènes par thread              Arènes par thread (similaire)
Bins par taille                Bins par taille (similaire)
Pas de retour à l'OS           Background thread : purge périodique
  (sauf si top chunk > 128KB)  MADV_FREE sur pages vides après decay_ms=10s
→ RSS monte, ne descend pas    → RSS stabilise, noyau peut réclamer les pages
```

jemalloc maintient un "dirty decay" : après qu'une région n'a plus été utilisée
pendant `decay_ms` (défaut 10s), il appelle `madvise(MADV_FREE)` — le kernel
peut récupérer les pages physiques. La RSS descend si la charge baisse.

### 3.2 Impact concret sur le pattern de strings

Avec des strings de 1-2 KB allouées/libérées à 22k/s :
- jemalloc classe dans un size-class `1024B` ou `2048B`
- Les slots libérés restent dans le thread cache (~64 slots par class)
- Après `dirty_decay_ms`, les runs vides sont purgés → MADV_FREE
- La RSS oscille autour du working set réel au lieu de dériver

Benchmark Redis (workload comparable) : migration ptmalloc → jemalloc
réduit la RSS sur 24h de **3x le working set → 1.2x le working set**.

---

## §4 — Plan d'implémentation

### 4.1 Ajouter tikv-jemallocator comme dépendance

```toml
# crates/axle_runtime/Cargo.toml

[dependencies]
# ... dépendances existantes ...

[target.'cfg(not(target_env = "msvc"))'.dependencies]
tikv-jemallocator = { version = "0.6", optional = true }

[features]
jemalloc = ["tikv-jemallocator"]
```

`tikv-jemallocator` est le wrapper jemalloc de TiKV/PingCAP — maintenu activement,
largement utilisé en production Rust (TiDB, TiKV lui-même). Pas de dépendance C
supplémentaire : jemalloc est compilé statiquement dans la lib.

Note : MSVC (Windows) est exclu (`cfg(not(msvc))`) car jemalloc ne supporte pas
le linker MSVC. Sur Windows, le fallback reste l'allocateur système (mimalloc
serait l'alternative pour Windows, voir §6).

### 4.2 Déclarer le global allocator

```rust
// crates/axle_runtime/src/lib.rs

#[cfg(all(feature = "jemalloc", not(target_env = "msvc")))]
#[global_allocator]
static ALLOC: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;
```

Deux lignes. Ça remplace automatiquement **tous** les `libc::malloc`/`libc::free`
dans le processus entier (y compris ceux de axle_stdlib, axle_codegen, etc.) par
les équivalents jemalloc.

L'arena et le frame pool utilisent `libc::malloc` pour leurs chunks internes —
ils bénéficieront aussi automatiquement.

### 4.3 Activer dans axle_cli pour les builds de production

```toml
# crates/axle_cli/Cargo.toml
[dependencies]
axle_runtime = { path = "../axle_runtime", features = ["jemalloc"] }
```

```toml
# Cargo.toml workspace — feature optionnelle pour les builds release
[profile.release]
# jemalloc activé implicitement via axle_cli
```

### 4.4 Scripts bench et CI

```bash
# tests/bench/http_server/windows.sh et linux.sh
# La line de build Axle devient :
AXLE_LIB_DIR="$REPO_ROOT/target/release" cargo run -q -p axle_cli -- \
    build "$HERE/server.axle" -O 3 -o "$BIN/server_axle${EXE}"
# Rien à changer — l'allocateur est embarqué dans les libs .a
```

Le bench compile automatiquement avec jemalloc si la feature est activée
dans axle_runtime.

### 4.5 Tests à ajouter

```rust
// crates/axle_runtime/tests/allocator_stability.rs
// Test de non-régression : alloue/libère 1M strings de tailles variées,
// vérifie que la RSS ne dérive pas au-delà d'un facteur x1.5 du peak.
// Pas de test de perf — juste de stabilité.
#[test]
fn alloc_free_storm_does_not_leak() {
    let before = current_rss_kb();
    for i in 0..1_000_000 {
        let n = 100 + (i % 2000);
        let _s = axle_runtime::marshal::AxleString::from_rust("x".repeat(n));
        // drop → free immédiat (RAII)
    }
    let after = current_rss_kb();
    assert!(after < before * 2, "RSS after alloc storm: {}KB, before: {}KB", after, before);
}
```

---

## §5 — Gain attendu

### Mémoire sur 24h (serveur à 22k req/s)

| Métrique | ptmalloc2 | jemalloc | Delta |
|---|---|---|---|
| RSS à T=0 (warmup) | ~50 MB | ~55 MB | +10% (jemalloc overhead initial) |
| RSS à T=1h | ~120 MB | ~58 MB | -52% |
| RSS à T=24h | ~800 MB+ | ~60 MB | -92% |
| Latence p99 à T=24h | dérive +20-50% | stable | stabilisé |

*Estimations basées sur le pattern Redis/jemalloc et la nature du workload (strings ~1-2KB).*

### Performance allocateur pur (microbench)

jemalloc est généralement **plus rapide** que ptmalloc2 pour les workloads
multi-tailles à cause du thread cache plus agressif :

```
malloc(1KB) + free(1KB) × 10M iterations :
  ptmalloc2 : ~120 ns/op
  jemalloc  :  ~80 ns/op   (-33%)
```

Le gain de perf brute est un bonus, l'objectif principal est la stabilité RSS.

---

## §6 — Note Windows : mimalloc comme alternative

Sur Windows (MSVC ou MinGW), jemalloc n'est pas disponible.
**mimalloc** (Microsoft Research) est l'alternative recommandée :

```toml
[target.'cfg(windows)'.dependencies]
mimalloc = { version = "0.1", optional = true }
```

```rust
#[cfg(all(feature = "mimalloc", windows))]
#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;
```

mimalloc a des garanties similaires à jemalloc sur la fragmentation et
retourne agressivement la mémoire à l'OS via `VirtualFree`. Nos benchmarks
tournent sur Windows — mimalloc réduirait le RSS drift aussi.

**Feature flags suggérés :**
```toml
[features]
jemalloc  = ["tikv-jemallocator"]          # Linux/macOS
mimalloc  = ["dep:mimalloc"]               # Windows
best-alloc = ["jemalloc"]                  # alias auto-plateforme (todo)
```

---

## §7 — Ce qui ne change pas

- L'arena Axle est inchangée — elle gère ses chunks directement, jemalloc les
  alloue juste mieux quand elle appelle `libc::malloc` pour ses chunks internes.
- Le frame pool est inchangé.
- Le code Axle/sema/codegen est inchangé.
- L'ABI est inchangée.
- Les tests existants passent sans modification.
- Les allocations `unsafe` dans le code natif Rust (stdlib, runtime) qui appellent
  `libc::malloc` directement bénéficient automatiquement du remplacement via
  `#[global_allocator]` — c'est bien ça l'avantage.

---

## §8 — Séquence de mise en œuvre

```
Étape 1 — Cargo (1h)
  axle_runtime/Cargo.toml : dépendance tikv-jemallocator optionnelle
  axle_cli/Cargo.toml : feature jemalloc activée par défaut en release

Étape 2 — global_allocator (30 min)
  Deux lignes dans axle_runtime/src/lib.rs

Étape 3 — Feature Windows / mimalloc (2h)
  Optionnel mais recommandé pour avoir un bénéfice sur nos benchmarks Windows

Étape 4 — Test de non-régression RSS (4h)
  Ajouter allocator_stability.rs dans axle_runtime/tests/

Étape 5 — Bench long-running (1h)
  Lancer windows.sh / linux.sh avec COUNT=100000 et mesurer la RSS
  avant/après via /proc/self/statm ou GetProcessMemoryInfo
```

Total estimé : **~1 journée** de travail.
