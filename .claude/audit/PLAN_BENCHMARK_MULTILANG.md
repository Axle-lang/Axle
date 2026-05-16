# PLAN — PIPELINE BENCHMARK MULTI-LANGAGE AXLE

> **État au 2026-05-10**
>
> - **Phase C (runner Rust)** : réalisée **in-tree** dans `crates/axle_bench/`
>   plutôt que dans un repo séparé. Le crate fournit :
>   - mesure wall/user/system + peak RSS cross-platform (`process::time_command`,
>     `Stats::with_peak_rss`, wait4 sous Unix, `GetProcessMemoryInfo` sous Windows) ;
>   - sweep `(lang, opt_level)` pour Axle / C++ (clang) / Rust (rustc) avec
>     warmup, `--min-seconds` calibré sur la médiane, et clamp `MAX_AUTO_RUNS` ;
>   - validation correctness inter-langage (`all_outputs_match` + normalise
>     CRLF/trim) ;
>   - rapport JSON (`BenchReport` schemaVersion + meta host/tools) et rapport texte coloré ;
>   - profiling flamegraph (Linux : perf + inferno ; Windows : blondie).
>   La commande est exposée via `axle bench` et `axle profile` dans
>   `crates/axle_cli/src/main.rs`. Toute la phase C ci-dessous a donc été supprimée.
> - **Benchmarks multi-langage existants** dans `tests/debug/` :
>   `intensive.{axle,c,cpp,rs}`, `nucleotides.{axle,c,cpp,rs}`,
>   `mandelbrot.{axle,cpp,rs}`. Les 5 benchs multi-lang **nommés** par la
>   Phase B (matmul, primes_sieve, string_concat, fibonacci, nbody) **n existent
>   pas sous ces noms**, ainsi que les 3 micros (ownership_chain,
>   exception_polling, arena_alloc) et les 2 flamegraph targets — Phase B reste donc.
> - **Phase A (repo séparé `axle-benchmarks`)** : non fait — l implémentation est
>   in-tree. Conservée si on souhaite un jour extraire un repo dédié.
> - **Phase E (`publish_binary` côté axle-dev)** : non fait. `.gitlab/ci/build.yml`
>   produit bien le binaire mais avec `expire_in: 1 month`, pas `never`, et le job
>   ne s appelle pas `publish_binary`.
> - **Phases D / F / G** : non faites (aucun repo `axle-benchmarks` ni
>   `axle-website`, aucun multi-project trigger configuré).
>
> Index des phases mis à jour en conséquence (Phase C retirée).

**Objectif** : Mettre en place un système de mesure de performance comparative pour le compilateur Axle avec :
- Mesures Axle aux 4 niveaux d'optimisation (`-O0`, `-O1`, `-O2`, `-O3`)
- Comparaisons côte-à-côte avec C++ (clang `-O0` → `-O3`) et Rust (rustc `-O1` → `-O3`)
- Programmes équivalents par benchmark, validés par output identique
- Pipeline GitLab CI/CD déclenché explicitement (push master ou tag), pas de cron
- Artifacts permanents consultables par le site `axle-website`
- Flame graphs SVG pour le profiling

**Architecture finale** :
- 3 repos GitLab séparés : `axle-dev`, `axle-benchmarks`, `axle-website`
- Pipelines indépendants avec multi-project triggers
- Site = consommateur passif d'un artifact unique consolidé

**Public** : ce document est destiné à être donné à Claude Code phase par phase. Toutes les informations nécessaires sont dans ce document — Claude Code n'a pas besoin de documents annexes.

**Convention de commit** : `[bench-X.N] description` pour `axle-benchmarks`, `[bench-ci-X.N]` pour les changements CI dans `axle-dev`/`axle-website`.

---

## 🎯 ARCHITECTURE D'ENSEMBLE

```
┌───────────────────────────────────────────────────────────────┐
│  axle-dev (compilateur — INCHANGÉ par ce plan)                │
│  ──────────────────────────────────────────────                │
│   • crates/* (compilateur Rust)                                │
│   • tests/samples/problems/* (Euler — correctness)             │
│   • CI : build + tests fonctionnels                            │
│                                                                │
│   Produit : binaire `axle` (artifact GitLab, expire_in: never) │
└──────────────────────────┬─────────────────────────────────────┘
                           │
                           │ artifact: axle binary
                           ▼
┌───────────────────────────────────────────────────────────────┐
│  axle-benchmarks (NOUVEAU — projet de ce plan)                 │
│  ─────────────────────────────────────────────                 │
│   • benchmarks/micro/    (Axle-only)                           │
│   • benchmarks/multi-lang/ (Axle + C++ + Rust)                 │
│   • tools/runner/        (crate Rust hyperfine wrapper)        │
│   • CI :                                                       │
│     ├── fetch axle binary depuis axle-dev                      │
│     ├── install clang + rustc                                  │
│     ├── compile C++/Rust + Axle aux opt levels demandés        │
│     ├── valide correctness (outputs identiques)                │
│     ├── hyperfine 50 runs sur chaque variant                   │
│     ├── samply pour flamegraphs                                │
│     └── output: results.json (artifact, expire_in: never)      │
└──────────────────────────┬─────────────────────────────────────┘
                           │
                           │ artifact: results.json + svg/
                           ▼
┌───────────────────────────────────────────────────────────────┐
│  axle-website (vitrine — modifié par ce plan)                  │
│  ─────────────────────────────────────────────                 │
│   • src/* (SvelteKit)                                          │
│   • CI :                                                       │
│     ├── fetch results.json depuis axle-benchmarks              │
│     ├── npm run build                                          │
│     └── deploy → axle-lang.dev/performance                     │
└────────────────────────────────────────────────────────────────┘
```

### Stratégie de récupération du binaire Axle

Le runner dans `axle-benchmarks` adopte une **stratégie hybride** :
- **D2 par défaut** : fetch l'artifact `axle` depuis `axle-dev` via GitLab API (rapide)
- **D1 fallback** : si l'artifact n'est pas disponible (commit ancien, artifact expiré), clone `axle-dev` et build localement

---

## 📐 LE BENCHMARK : DÉFINITION

Un **benchmark** est un dossier dans `axle-benchmarks/benchmarks/` contenant :
- Un `bench.toml` qui décrit les langages testés et la validation
- Une implémentation par langage (`axle.axle`, `cpp.cpp`, `rust.rs`)
- Un fichier `expected.txt` contenant l'output attendu (identique pour tous les langages)
- Un `README.md` optionnel décrivant l'algorithme

**Règle d'or** : tous les variants d'un même benchmark doivent produire le **même output**. Sinon le bench est invalidé (sema check inter-langage). C'est ce qui garantit qu'on compare des choses comparables.

---

## 🗂️ INDEX DES PHASES

| Phase | Description | Effort | Repo concerné |
|-------|-------------|--------|---------------|
| **A** | Setup repo `axle-benchmarks` + structure | 1h | axle-benchmarks |
| **B** | Définir 8 benchmarks initiaux (5 multi-lang + 3 Axle-only) | 4-6h | axle-benchmarks |
| **C** | ~~Crate Rust `runner`~~ | DONE in-tree (`crates/axle_bench/`) | — |
| **D** | CI `.gitlab-ci.yml` côté `axle-benchmarks` | 2-3h | axle-benchmarks |
| **E** | Modifs `axle-dev` : exposer l'artifact `axle` | 1h | axle-dev |
| **F** | Modifs `axle-website` : page `/performance` consomme | 4-5h | axle-website |
| **G** | Multi-project trigger + tests bout-en-bout | 1-2h | les trois |

---

## 📋 RÈGLES D'EXÉCUTION POUR CLAUDE CODE

1. **Une tâche = un commit atomique** avec message conventionnel
2. **Tester localement avant de pousser** : pour chaque tâche, valider qu'elle fonctionne hors CI
3. **Pas de modification du compilateur Axle** (`axle-dev/crates/`) dans ce plan, sauf phase E (CI uniquement)
4. **Pas de modification des programmes Euler** (`axle-dev/tests/samples/problems/`)
5. **En cas d'ambiguïté** : s'arrêter, expliquer le doute, demander confirmation
6. **Préserver les conventions du codebase existant** (style Rust, naming, etc.)

---

# 🏗️ PHASE A — SETUP REPO `axle-benchmarks`

## **TÂCHE A.1 — Créer le repo et la structure**

### Localisation
- Créer un nouveau projet GitLab `axle-benchmarks` (privé ou public selon ta préférence — recommandé public pour transparence)
- Cloner localement à côté de `axle-dev`

### À faire

#### 1. Créer le projet sur GitLab
- Nom : `axle-benchmarks`
- Description : "Performance benchmarks for the Axle programming language. Multi-language comparison (Axle / C++ / Rust)."
- Visibilité : Public (recommandé) ou Internal selon ta politique
- Initialiser avec README

#### 2. Cloner et créer la structure
```
axle-benchmarks/
├── README.md                       # explique le projet
├── LICENSE
├── .gitignore                      # /target/, *.swp, .env, results-local/
├── .gitlab-ci.yml                  # rempli en phase D
├── bench.toml                      # config globale (warmup, runs, etc.)
├── benchmarks/
│   ├── multi-lang/                 # benchs avec C++/Rust equivalents
│   │   └── README.md               # convention multi-lang
│   ├── micro/                      # benchs Axle-only (features signature)
│   │   └── README.md
│   └── flamegraph/                 # programmes pour flame graphs
│       └── README.md
├── tools/
│   └── runner/                     # crate Rust qui orchestre tout
│       └── Cargo.toml              # rempli en phase C
└── docs/
    ├── adding-a-benchmark.md       # guide contributeur
    └── format-results.md           # spec du JSON output
```

#### 3. Rédiger `README.md` racine
Doit contenir :
- Description du projet (1 paragraphe)
- Architecture (lien vers ce schéma simplifié)
- Liens vers `axle-dev` et `axle-website`
- Section "Running locally" :
  ```bash
  # Build runner
  cargo build --release --manifest-path tools/runner/Cargo.toml
  
  # Run all benchmarks (requires axle binary in PATH or --axle-bin)
  ./tools/runner/target/release/runner --axle-bin /path/to/axle --output results.json
  
  # Run a single benchmark
  ./tools/runner/target/release/runner --filter matmul --output results.json
  
  # Run only Axle (skip C++/Rust)
  ./tools/runner/target/release/runner --languages axle --output results.json
  ```
- Section "CI triggers" (rempli après phase D)
- Lien vers `docs/adding-a-benchmark.md`

#### 4. Rédiger `bench.toml` racine
```toml
# axle-benchmarks/bench.toml
# Global configuration for the benchmark runner.

[hyperfine]
warmup = 5
runs = 50
shell = "none"

[languages.axle]
opt_levels = ["O0", "O1", "O2", "O3"]
file_extension = "axle"

[languages.cpp]
opt_levels = ["O0", "O1", "O2", "O3"]
compiler = "clang++"
std = "c++20"
flags = ["-march=native"]
file_extension = "cpp"

[languages.rust]
# rustc -O is essentially -C opt-level=3, but we test multiple levels via -C opt-level=N
opt_levels = ["O1", "O2", "O3"]
compiler = "rustc"
edition = "2021"
flags = ["-C", "target-cpu=native"]
file_extension = "rs"

[exclusions]
# Format: "<category>/<benchmark_name>"
# Use this to temporarily disable a broken benchmark without removing files
disabled = []

[validation]
# How to compare outputs across languages
strategy = "exact_match"
# When tolerate_trailing_whitespace = true, trim trailing newlines/spaces
tolerate_trailing_whitespace = true
# When tolerate_floating_point_diff = true, allow N decimals difference
# (not used for MVP — we expect exact match)
tolerate_floating_point_diff = false
```

### Validation
- Le repo existe sur GitLab
- L'arborescence est créée
- README et bench.toml racine sont rédigés
- `git push` initial réussit

### Pièges
- Choisir une licence : MIT ou Apache-2.0 sont les standards de l'écosystème. À synchroniser avec axle-dev si déjà choisie.
- Ne PAS commiter de `target/` ou de fichiers temporaires.

---

## **TÂCHE A.2 — Documenter les conventions**

### Localisation
- `docs/adding-a-benchmark.md`
- `docs/format-results.md`

### À faire

#### `docs/adding-a-benchmark.md`
Documente :
1. **Choix de catégorie** : `multi-lang`, `micro`, ou `flamegraph` ?
2. **Structure d'un dossier de benchmark** :
   ```
   benchmarks/multi-lang/<bench_name>/
   ├── bench.toml              # spec de ce bench (override le global)
   ├── axle.axle               # implémentation Axle
   ├── cpp.cpp                 # implémentation C++ (multi-lang only)
   ├── rust.rs                 # implémentation Rust (multi-lang only)
   ├── expected.txt            # output attendu (newline-terminated)
   └── README.md               # description, algo, paramètres
   ```
3. **Format du `bench.toml` par bench** :
   ```toml
   name = "matmul_256"
   description = "Naive 256×256 matrix multiplication"
   tags = ["numerical", "hot-loop", "cache-friendly"]
   
   # Override le global si besoin
   # [hyperfine]
   # runs = 100
   
   # Quels langages tester (default = tous depuis le global)
   [languages]
   axle = { source = "axle.axle" }
   cpp = { source = "cpp.cpp" }
   rust = { source = "rust.rs" }
   
   [validation]
   expected_output_file = "expected.txt"
   
   [timeouts]
   compile_seconds = 60
   runtime_seconds = 30
   ```
4. **Règles inter-langage** :
   - Tous les variants doivent produire **exactement** la même sortie
   - Tous doivent utiliser le **même algorithme** conceptuel (commenter en tête de fichier)
   - Pas d'imports de libs externes (juste stdlib)
   - Pas de threading (mono-thread pour comparer fairly)
5. **Workflow d'ajout** :
   - Créer le dossier
   - Écrire les implémentations
   - Tester localement : `runner --filter <bench_name>`
   - Vérifier que les outputs match
   - Pousser

#### `docs/format-results.md`
Documente le schéma JSON de l'output. Voir Phase C.10 pour le format complet.

### Validation
- Les deux fichiers existent et sont compréhensibles
- Un nouveau contributeur peut ajouter un bench en suivant la doc

---

# 📐 PHASE B — DÉFINIR LES 8 BENCHMARKS INITIAUX

**Objectif** : créer 8 benchmarks de référence — 5 multi-langage et 3 Axle-only.

**Important** : tous les programmes doivent compiler et tourner avec le compilateur Axle dans son état actuel. Si une feature manque, adapter le bench pour ne pas l'utiliser.

## **TÂCHE B.1 — Bench multi-lang : `matmul`**

### Localisation
- `benchmarks/multi-lang/matmul/`

### Description
Multiplication matricielle 128×128 (deux matrices remplies via formule simple), output un checksum.

**Choix de la taille** : 128×128 plutôt que 512×512 pour que le bench tourne en quelques secondes en `-O3`. Si trop court (< 10ms), augmenter à 256.

### À faire

#### `benchmarks/multi-lang/matmul/bench.toml`
```toml
name = "matmul_128"
description = "Naive 128×128 matrix multiplication"
tags = ["numerical", "hot-loop", "cache-friendly"]

[languages]
axle = { source = "axle.axle" }
cpp = { source = "cpp.cpp" }
rust = { source = "rust.rs" }

[validation]
expected_output_file = "expected.txt"

[timeouts]
compile_seconds = 60
runtime_seconds = 60
```

#### `benchmarks/multi-lang/matmul/axle.axle`
```axle
// Naive 128×128 matrix multiplication.
// Algorithm: triple nested loop, no blocking, no SIMD hints.
// Both matrices initialised via M[i][j] = (i * 7 + j * 3) % 17.
// Output: checksum (sum of all elements of result matrix).

const N : i32 = 128;

fn fill_matrix(m: i32[][], offset: i32) : void {
    let i : i32 = 0;
    while (i < N) {
        let j : i32 = 0;
        while (j < N) {
            m[i][j] = (i * 7 + j * 3 + offset) % 17;
            j = j + 1;
        }
        i = i + 1;
    }
}

fn multiply(a: i32[][], b: i32[][], c: i32[][]) : void {
    let i : i32 = 0;
    while (i < N) {
        let j : i32 = 0;
        while (j < N) {
            let sum : i32 = 0;
            let k : i32 = 0;
            while (k < N) {
                sum = sum + a[i][k] * b[k][j];
                k = k + 1;
            }
            c[i][j] = sum;
            j = j + 1;
        }
        i = i + 1;
    }
}

fn checksum(m: i32[][]) : i32 {
    let s : i32 = 0;
    let i : i32 = 0;
    while (i < N) {
        let j : i32 = 0;
        while (j < N) {
            s = s + m[i][j];
            j = j + 1;
        }
        i = i + 1;
    }
    return s;
}

fn main() : void {
    // Note: si Axle ne supporte pas i32[][] en allocation directe,
    // adapter avec un i32[N*N] et indexer manuellement.
    let a : i32[][] = ...;  // À adapter selon le support Axle d'arrays 2D
    let b : i32[][] = ...;
    let c : i32[][] = ...;
    fill_matrix(a, 0);
    fill_matrix(b, 1);
    multiply(a, b, c);
    println(checksum(c));
}
```

**⚠️ Important** : Claude Code doit **vérifier ce qui marche en Axle** avant de finaliser le code. Si les arrays 2D dynamiques ne sont pas supportés, utiliser un tableau 1D de taille `N*N` avec indexing manuel `i*N+j`. Tester avec `axle build` avant de commiter.

#### `benchmarks/multi-lang/matmul/cpp.cpp`
```cpp
// Naive 128×128 matrix multiplication.
// Algorithm: triple nested loop, no blocking, no SIMD hints.
// Both matrices initialised via M[i][j] = (i * 7 + j * 3) % 17.
// Output: checksum (sum of all elements of result matrix).

#include <cstdio>

constexpr int N = 128;

static int A[N][N];
static int B[N][N];
static int C[N][N];

void fill_matrix(int m[N][N], int offset) {
    for (int i = 0; i < N; i++) {
        for (int j = 0; j < N; j++) {
            m[i][j] = (i * 7 + j * 3 + offset) % 17;
        }
    }
}

void multiply() {
    for (int i = 0; i < N; i++) {
        for (int j = 0; j < N; j++) {
            int sum = 0;
            for (int k = 0; k < N; k++) {
                sum += A[i][k] * B[k][j];
            }
            C[i][j] = sum;
        }
    }
}

int checksum() {
    int s = 0;
    for (int i = 0; i < N; i++) {
        for (int j = 0; j < N; j++) {
            s += C[i][j];
        }
    }
    return s;
}

int main() {
    fill_matrix(A, 0);
    fill_matrix(B, 1);
    multiply();
    printf("%d\n", checksum());
    return 0;
}
```

#### `benchmarks/multi-lang/matmul/rust.rs`
```rust
// Naive 128×128 matrix multiplication.
// Algorithm: triple nested loop, no blocking, no SIMD hints.
// Both matrices initialised via M[i][j] = (i * 7 + j * 3) % 17.
// Output: checksum (sum of all elements of result matrix).

const N: usize = 128;

fn fill_matrix(m: &mut [[i32; N]; N], offset: i32) {
    for i in 0..N {
        for j in 0..N {
            m[i][j] = (i as i32 * 7 + j as i32 * 3 + offset) % 17;
        }
    }
}

fn multiply(a: &[[i32; N]; N], b: &[[i32; N]; N], c: &mut [[i32; N]; N]) {
    for i in 0..N {
        for j in 0..N {
            let mut sum = 0;
            for k in 0..N {
                sum += a[i][k] * b[k][j];
            }
            c[i][j] = sum;
        }
    }
}

fn checksum(m: &[[i32; N]; N]) -> i32 {
    let mut s = 0;
    for i in 0..N {
        for j in 0..N {
            s += m[i][j];
        }
    }
    s
}

fn main() {
    let mut a = [[0i32; N]; N];
    let mut b = [[0i32; N]; N];
    let mut c = [[0i32; N]; N];
    fill_matrix(&mut a, 0);
    fill_matrix(&mut b, 1);
    multiply(&a, &b, &mut c);
    println!("{}", checksum(&c));
}
```

#### `benchmarks/multi-lang/matmul/expected.txt`
**À calculer** : Compiler le programme C++ ou Rust avec `clang++ -O0 cpp.cpp -o /tmp/matmul && /tmp/matmul > expected.txt`. Cette valeur de checksum dépend de la formule, donc à fixer au début du dev.

#### `benchmarks/multi-lang/matmul/README.md`
```markdown
# matmul

Naive 128×128 matrix multiplication, integer arithmetic only.

## Algorithm

Triple nested loop. No blocking, no SIMD, no parallelism.

Both input matrices A and B are initialised with `M[i][j] = (i * 7 + j * 3 + offset) % 17`.
Result C = A × B.
Output is the checksum of all elements of C.

## Why this benchmark

- Tests integer arithmetic in tight loops
- Tests cache-friendly access patterns (A row-major + B column-traversal)
- Tests compiler's ability to optimise nested loops (loop interchange, vectorisation)
- Cross-language : `clang++` and `rustc` heavily optimise this — Axle should match.

## Expected behavior at -O3

- C++: ~5-15ms (auto-vectorised, possibly SIMD)
- Rust: ~5-15ms (similar to C++)
- Axle: target similar performance once TBAA + fast-math are in place
```

### Validation
- Compiler Axle, C++, Rust → outputs identiques
- Lancer `runner --filter matmul --languages axle,cpp,rust` localement
- Le checksum dans `expected.txt` est fixé une fois pour toutes

### Pièges
- Si Axle ne supporte pas les arrays 2D natifs, **adapter** mais documenter : utiliser `i32[]` de taille N*N avec indexing manuel
- Vérifier que `(i*7+j*3+offset) % 17` ne déborde jamais en i32 (largement OK : max ~2000)
- Le checksum peut négatif/wrap selon les bornes — c'est OK tant que les 3 langages produisent la même valeur

---

## **TÂCHE B.2 — Bench multi-lang : `primes_sieve`**

### Localisation
- `benchmarks/multi-lang/primes_sieve/`

### Description
Crible d'Ératosthène jusqu'à 100 000, output le 10 000ème nombre premier.

### À faire

Suivre le même pattern que B.1 :

#### `axle.axle`
```axle
// Sieve of Eratosthenes up to LIMIT, print the Nth prime found.
// Uses a boolean array of size LIMIT (no bit-packing).

const LIMIT : i32 = 100000;
const NTH : i32 = 9999;  // 0-indexed → 10000th prime

fn main() : void {
    let sieve : i32[] = ...; // Array de taille LIMIT, init à 1 (true)
    // Note: si Axle a un type `bool[]`, l'utiliser. Sinon i32 avec 0/1.
    
    let i : i32 = 0;
    while (i < LIMIT) {
        sieve[i] = 1;
        i = i + 1;
    }
    sieve[0] = 0;
    sieve[1] = 0;
    
    let p : i32 = 2;
    while (p * p < LIMIT) {
        if (sieve[p] == 1) {
            let m : i32 = p * p;
            while (m < LIMIT) {
                sieve[m] = 0;
                m = m + p;
            }
        }
        p = p + 1;
    }
    
    let count : i32 = 0;
    let nth_prime : i32 = 0;
    let n : i32 = 2;
    while (n < LIMIT) {
        if (sieve[n] == 1) {
            if (count == NTH) {
                nth_prime = n;
                n = LIMIT;  // break out
            } else {
                count = count + 1;
                n = n + 1;
            }
        } else {
            n = n + 1;
        }
    }
    println(nth_prime);
}
```

#### `cpp.cpp` et `rust.rs`
Implémentations équivalentes.

#### `expected.txt`
Le 10000ème nombre premier est **104729** (vérifiable avec n'importe quel langage).

### Tags
`tags = ["integer", "array", "branch-heavy"]`

---

## **TÂCHE B.3 — Bench multi-lang : `string_concat`**

### Localisation
- `benchmarks/multi-lang/string_concat/`

### Description
Concaténer 5000 fois la chaîne `"x"` à un accumulateur, print la length.

**Important** : ce bench teste les patterns d'allocation. Très différent entre langages :
- C++ : `std::string` avec growth amorti
- Rust : `String::push_str` avec growth amorti
- Axle : selon implémentation des strings (refcount? COW? plain heap?)

### À faire

#### `axle.axle`
```axle
fn main() : void {
    let s : string = "";
    let i : i32 = 0;
    while (i < 5000) {
        s = s + "x";
        i = i + 1;
    }
    println(s.length());  // adapter selon API Axle pour len de string
}
```

#### `cpp.cpp`
```cpp
#include <cstdio>
#include <string>

int main() {
    std::string s;
    for (int i = 0; i < 5000; i++) {
        s += "x";
    }
    printf("%zu\n", s.length());
    return 0;
}
```

#### `rust.rs`
```rust
fn main() {
    let mut s = String::new();
    for _ in 0..5000 {
        s.push('x');
    }
    println!("{}", s.len());
}
```

#### `expected.txt`
```
5000
```

### Tags
`tags = ["allocation", "string", "growth-amortised"]`

---

## **TÂCHE B.4 — Bench multi-lang : `fibonacci`**

### Localisation
- `benchmarks/multi-lang/fibonacci/`

### Description
Calcul itératif du 45ème nombre de Fibonacci. Bench très court (< 1ms en O3) — sert à mesurer l'overhead de la fonction main + setup runtime.

### À faire

#### `axle.axle`
```axle
fn fib(n : i32) : i64 {
    let a : i64 = 0;
    let b : i64 = 1;
    let i : i32 = 0;
    while (i < n) {
        let tmp : i64 = a + b;
        a = b;
        b = tmp;
        i = i + 1;
    }
    return a;
}

fn main() : void {
    println(fib(45));
}
```

#### `cpp.cpp` et `rust.rs`
Équivalents.

#### `expected.txt`
fib(45) = **1134903170**

### Tags
`tags = ["startup-overhead", "trivial", "no-allocation"]`

---

## **TÂCHE B.5 — Bench multi-lang : `nbody`**

### Localisation
- `benchmarks/multi-lang/nbody/`

### Description
Simulation N-body classique sur 5 corps (le système solaire), 1000 itérations. Bench floating-point, classique du Computer Language Benchmarks Game.

**Important** : ce bench utilise des f64. Si Axle a des limitations sur les f64 (sqrt, etc.), adapter l'algorithme ou utiliser un calcul plus simple (stepping linéaire au lieu d'intégration symplectique).

### À faire

Implémenter d'abord en C++ (référence), faire tourner pour générer `expected.txt`, puis porter en Rust et Axle.

**Note** : si la complexité de l'algo N-body classique est trop élevée pour Axle actuellement (besoin de `sqrt`, structures avec champs `f64`, etc.), **simplifier** : par exemple, simulation 2D avec 3 corps et 100 itérations.

### Tags
`tags = ["floating-point", "math-heavy", "fast-math-sensitive"]`

---

## **TÂCHE B.6 — Bench Axle-only : `ownership_chain`**

### Localisation
- `benchmarks/micro/ownership_chain/`

### Description
Démontre l'efficacité du système d'ownership 4-modes d'Axle. Pas d'équivalent C++/Rust direct (Rust aurait un équivalent mais c'est moins parlant pour le marketing).

### À faire

#### `axle.axle`
Programme qui :
1. Crée 1000 objets `own<MyClass>`
2. Les passe à des fonctions qui les consomment puis les retournent
3. Mesure : ce que le compilateur Axle fait du transfer ownership

**But** : montrer que le transfer ownership est zero-cost en O3 (devrait s'inliner et disparaître).

#### `bench.toml`
```toml
name = "ownership_chain"
description = "1000 own<T> transfers through a chain of consuming functions"
tags = ["axle-feature", "ownership", "zero-cost-abstraction"]

[languages]
axle = { source = "axle.axle" }
# Pas de C++/Rust pour ce bench — Axle-only

[validation]
expected_output_file = "expected.txt"
```

### Tags
`tags = ["axle-feature", "ownership"]`

---

## **TÂCHE B.7 — Bench Axle-only : `exception_polling`**

### Localisation
- `benchmarks/micro/exception_polling/`

### Description
Mesure l'overhead du polling d'exception après chaque call dans le hot path. Compare un programme avec beaucoup de calls non-throwing (qui devraient skipper le polling grâce à `may_throw`) vs avec calls throwing.

### À faire

Deux variants :
- `axle.axle` : 1M calls à une fonction non-throwing → mesure l'overhead minimal
- (Pas de variant alternatif pour MVP, mais documenter le but)

### Tags
`tags = ["axle-feature", "exception", "may-throw-optimisation"]`

---

## **TÂCHE B.8 — Bench Axle-only : `arena_alloc`**

### Localisation
- `benchmarks/micro/arena_alloc/`

### Description
Allocation massive dans l'arena (100k petits objets), puis reset arena. Compare l'efficacité vs malloc/free traditionnel.

### À faire

#### `axle.axle`
Programme qui alloue 100k `ArenaRef<SmallStruct>` et calcule un checksum.

### Tags
`tags = ["axle-feature", "arena-allocator", "fast-alloc"]`

---

## **TÂCHE B.9 — Programmes flamegraph**

### Localisation
- `benchmarks/flamegraph/`

### À faire
Créer 2 programmes "représentatifs" pour profiler le compilateur lui-même :

#### `compile_target.axle`
Programme de ~100 lignes utilisant un mix des features (classes, ownership, exceptions, generics si supporté). Sert à profiler **le compilateur** quand il compile ce programme.

#### `runtime_target.axle`
Programme de ~100 lignes qui fait un mix de travail (calcul + allocation + exceptions). S'exécute en ~3-5 secondes en O3. Sert à profiler **l'exécution**.

### Tags
Chacun avec `tags = ["flamegraph", "representative-workload"]`

---

<!-- PHASE C supprimée — implémentée in-tree dans crates/axle_bench/ (voir encart d'état en tête de fichier). -->

# 🚦 PHASE D — CI `.gitlab-ci.yml` POUR `axle-benchmarks`

## **TÂCHE D.1 — Pipeline GitLab `axle-benchmarks`**

### Localisation
- `axle-benchmarks/.gitlab-ci.yml`

### À faire

```yaml
# axle-benchmarks/.gitlab-ci.yml

stages:
  - prepare
  - bench
  - notify

variables:
  CARGO_HOME: $CI_PROJECT_DIR/.cargo
  CARGO_TERM_COLOR: always
  # ID numérique du projet axle-dev sur GitLab (à mettre dans Settings > CI/CD > Variables)
  # AXLE_DEV_PROJECT_ID: défini en var CI/CD
  # AXLE_DEV_BRANCH: branche à fetcher (default: master)
  AXLE_DEV_BRANCH: ${AXLE_DEV_BRANCH:-master}
  # ID numérique du projet axle-website
  # AXLE_WEBSITE_PROJECT_ID: défini en var CI/CD
  # AXLE_WEBSITE_TRIGGER_TOKEN: défini en var CI/CD (créé dans axle-website)

cache:
  key: ${CI_COMMIT_REF_SLUG}-runner
  paths:
    - .cargo/
    - tools/runner/target/

# ─── Stage: prepare ──────────────────────────────────────────
# Build le runner ET récupère le binaire axle

build_runner:
  stage: prepare
  image: rust:1.78-bookworm
  script:
    - cd tools/runner
    - cargo build --release
    - mv target/release/runner ../../runner-bin
  artifacts:
    paths:
      - runner-bin
    expire_in: 1 day

fetch_axle_binary:
  stage: prepare
  image: alpine:latest
  before_script:
    - apk add --no-cache curl jq unzip
  script:
    - mkdir -p axle-bin/
    # Stratégie D2 : fetch artifact depuis axle-dev
    - |
      echo "Fetching axle binary from axle-dev project $AXLE_DEV_PROJECT_ID, branch $AXLE_DEV_BRANCH"
      
      # Si AXLE_COMMIT_SHA est passé en variable (multi-project trigger), fetch ce commit-là
      # Sinon fetch latest sur la branche
      if [ -n "$AXLE_COMMIT_SHA" ]; then
        # Récupère le pipeline pour ce SHA, trouve le job "publish_binary", fetch son artifact
        PIPELINE_ID=$(curl --silent \
          --header "JOB-TOKEN: $CI_JOB_TOKEN" \
          "https://gitlab.com/api/v4/projects/$AXLE_DEV_PROJECT_ID/pipelines?sha=$AXLE_COMMIT_SHA" \
          | jq -r '.[0].id')
        
        if [ "$PIPELINE_ID" = "null" ] || [ -z "$PIPELINE_ID" ]; then
          echo "ERROR: No pipeline found for SHA $AXLE_COMMIT_SHA in axle-dev"
          exit 1
        fi
        
        # Trouver le job publish_binary
        JOB_ID=$(curl --silent \
          --header "JOB-TOKEN: $CI_JOB_TOKEN" \
          "https://gitlab.com/api/v4/projects/$AXLE_DEV_PROJECT_ID/pipelines/$PIPELINE_ID/jobs" \
          | jq -r '.[] | select(.name == "publish_binary") | .id')
        
        curl --location \
          --header "JOB-TOKEN: $CI_JOB_TOKEN" \
          --output axle-binary.zip \
          "https://gitlab.com/api/v4/projects/$AXLE_DEV_PROJECT_ID/jobs/$JOB_ID/artifacts"
      else
        # Fetch latest artifact sur la branche
        curl --location \
          --header "JOB-TOKEN: $CI_JOB_TOKEN" \
          --output axle-binary.zip \
          "https://gitlab.com/api/v4/projects/$AXLE_DEV_PROJECT_ID/jobs/artifacts/$AXLE_DEV_BRANCH/download?job=publish_binary"
      fi
      
      unzip axle-binary.zip
      # Le binaire est dans target/release/axle (selon ce que axle-dev publie)
      cp target/release/axle axle-bin/axle
      chmod +x axle-bin/axle
      ./axle-bin/axle --version
  artifacts:
    paths:
      - axle-bin/
    expire_in: 1 day

# ─── Stage: bench ────────────────────────────────────────────

benchmark:
  stage: bench
  image: ubuntu:24.04
  needs:
    - build_runner
    - fetch_axle_binary
  before_script:
    # Installer les compilateurs et tools
    - apt-get update
    - apt-get install -y --no-install-recommends \
        clang-18 \
        curl \
        wget \
        git \
        ca-certificates \
        build-essential \
        linux-perf \
        unzip
    
    # Symlink clang-18 → clang++ pour que le runner trouve clang++
    - ln -s $(which clang++-18) /usr/local/bin/clang++
    
    # Installer Rust (rustc en single-file mode)
    - curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --default-toolchain stable --profile minimal
    - export PATH="$HOME/.cargo/bin:$PATH"
    - rustc --version
    
    # Installer hyperfine
    - wget -q https://github.com/sharkdp/hyperfine/releases/download/v1.18.0/hyperfine_1.18.0_amd64.deb
    - dpkg -i hyperfine_1.18.0_amd64.deb
    - hyperfine --version
    
    # Installer flamegraph (cargo-flamegraph)
    - cargo install flamegraph --version 0.6.5 || echo "flamegraph install failed, continuing"
    
    # Permissions perf pour flamegraph
    - sysctl -w kernel.perf_event_paranoid=-1 || echo "Cannot lower perf_event_paranoid"
  
  script:
    - export PATH="$HOME/.cargo/bin:$PATH"
    
    # Préparer le binaire axle
    - chmod +x axle-bin/axle
    
    # Récupérer le commit SHA d'Axle utilisé (pour métadata)
    - export AXLE_COMMIT_SHA="${AXLE_COMMIT_SHA:-unknown}"
    
    # Lancer le runner
    - mkdir -p bench-output
    - |
      ./runner-bin \
        --axle-bin axle-bin/axle \
        --benchmarks-dir benchmarks \
        --output bench-output/results.json \
        --output-dir /tmp/bench-work \
        -v
    
    # Print résumé
    - cat bench-output/results.json | python3 -m json.tool | head -50
  
  artifacts:
    name: "benchmarks-${CI_COMMIT_SHORT_SHA}"
    paths:
      - bench-output/
    expire_in: never
    when: on_success
  
  rules:
    # Trigger sur push master
    - if: '$CI_COMMIT_BRANCH == "main" && $CI_PIPELINE_SOURCE == "push"'
    # Trigger sur tag bench-*
    - if: '$CI_COMMIT_TAG =~ /^bench-/'
    # Manuel via web UI
    - if: '$CI_PIPELINE_SOURCE == "web"'
    # Multi-project trigger depuis axle-dev
    - if: '$CI_PIPELINE_SOURCE == "pipeline"'
    - if: '$CI_PIPELINE_SOURCE == "trigger"'
  
  timeout: 3 hours

# ─── Stage: notify ───────────────────────────────────────────

notify_website:
  stage: notify
  image: alpine:latest
  needs:
    - benchmark
  before_script:
    - apk add --no-cache curl
  script:
    - |
      echo "Triggering axle-website rebuild with new benchmark data"
      curl --request POST \
        --form "token=$AXLE_WEBSITE_TRIGGER_TOKEN" \
        --form "ref=main" \
        --form "variables[BENCH_PIPELINE_ID]=$CI_PIPELINE_ID" \
        --form "variables[BENCH_JOB_ID]=$BENCHMARK_JOB_ID" \
        --form "variables[BENCH_COMMIT_SHA]=$CI_COMMIT_SHA" \
        "https://gitlab.com/api/v4/projects/$AXLE_WEBSITE_PROJECT_ID/trigger/pipeline"
  rules:
    - if: '$CI_COMMIT_BRANCH == "main" && $CI_PIPELINE_SOURCE == "push"'
    - if: '$CI_COMMIT_TAG =~ /^bench-/'
    - if: '$CI_PIPELINE_SOURCE == "web"'
    - if: '$CI_PIPELINE_SOURCE == "pipeline"'
    - if: '$CI_PIPELINE_SOURCE == "trigger"'
```

### Variables CI/CD à configurer (Settings → CI/CD → Variables)
- `AXLE_DEV_PROJECT_ID` = ID numérique du projet `axle-dev` sur GitLab
- `AXLE_WEBSITE_PROJECT_ID` = ID numérique du projet `axle-website`
- `AXLE_WEBSITE_TRIGGER_TOKEN` = token créé dans `axle-website` (Settings → CI/CD → Pipeline trigger tokens)
- (Optionnel) `AXLE_DEV_BRANCH` si tu veux fetcher autre chose que `master`

### Validation
- Push initial déclenche le pipeline complet
- Le job `fetch_axle_binary` réussit à récupérer le binaire
- Le job `benchmark` produit `results.json`
- Le job `notify_website` réussit (curl 201)

### Pièges
- **Coût CI** : 8 benchs × 11 variants × 50 runs ≈ 30-90 minutes. Surveiller les minutes CI.
- **Variabilité runners** : les shared runners GitLab ont une perf variable. Pour des mesures vraiment stables, utiliser un runner dédié plus tard.
- **`linux-perf`** sur shared runners peut ne pas marcher → flamegraph skip avec warning, pas crash. Vérifier que le runner gère ça gracefully.
- **`expire_in: never`** : les artifacts s'accumulent. Prévoir un cleanup mensuel manuel.

---

## **TÂCHE D.2 — Variant : pipeline depth (allégé vs complet)**

### À faire

Ajouter une stratégie pour avoir 2 modes :

#### Mode "quick" (par défaut sur push master)
- Hyperfine 10 runs (au lieu de 50)
- Skip flamegraph
- 8 benchs × 11 variants × 10 runs ≈ 5-15 min

#### Mode "deep" (sur tag `bench-deep-*`)
- Hyperfine 50 runs
- Avec flamegraphs
- 8 benchs × 11 variants × 50 runs ≈ 30-90 min

#### Comment
Ajouter dans `.gitlab-ci.yml` :
```yaml
benchmark:
  variables:
    BENCH_MODE: "quick"
  rules:
    - if: '$CI_COMMIT_TAG =~ /^bench-deep-/'
      variables:
        BENCH_MODE: "deep"
    - if: '$CI_COMMIT_BRANCH == "main"'
      variables:
        BENCH_MODE: "quick"
  script:
    - |
      if [ "$BENCH_MODE" = "deep" ]; then
        RUNNER_FLAGS=""
      else
        RUNNER_FLAGS="--max-runs 10 --skip-flamegraph"
      fi
      ./runner-bin --axle-bin axle-bin/axle $RUNNER_FLAGS ...
```

### Validation
- Push master → mode quick → terminé en < 15 min
- Tag bench-deep-vX.Y → mode deep → 30-90 min

---

# 🔧 PHASE E — MODIFS `axle-dev`

## **TÂCHE E.1 — Job `publish_binary` dans `axle-dev`**

### Localisation
- `axle-dev/.gitlab-ci.yml` (ajouter ou modifier)

### À faire

Ajouter un job qui produit le binaire `axle` en artifact public :

```yaml
publish_binary:
  stage: build  # ou un nouveau stage "publish"
  image: rust:1.78-bookworm
  variables:
    LLVM_SYS_181_PREFIX: /usr/lib/llvm-18
  before_script:
    - apt-get update
    - apt-get install -y llvm-18-dev libllvm18
  script:
    - cargo build --release -p axle_cli
    - ls -la target/release/axle  # vérification
  artifacts:
    name: "axle-${CI_COMMIT_SHORT_SHA}"
    paths:
      - target/release/axle
    expire_in: never  # permanent — utilisé par axle-benchmarks
  rules:
    - if: '$CI_COMMIT_BRANCH == "master"'
    - if: '$CI_COMMIT_TAG'
```

### Configurer Settings → CI/CD → Job token permissions

Pour que `axle-benchmarks` puisse fetch les artifacts via `CI_JOB_TOKEN` :
- `axle-dev` → Settings → CI/CD → Job token permissions
- "Authorized projects" → ajouter `axle-benchmarks`

OU plus simple : passer `axle-benchmarks` en "Allowed groups/projects" dans la config du token.

### Validation
- Le job `publish_binary` apparaît sur push master
- L'artifact `axle-<sha>.zip` est téléchargeable via UI GitLab
- `axle-benchmarks` peut le fetch via API (test manuel curl)

### Pièges
- **`expire_in: never`** : les artifacts s'accumulent. C'est OK pour un seul fichier de quelques MB, mais surveiller.
- Si `axle-dev` a déjà un job qui produit le binaire (e.g., un job `build`), pas besoin de doublon — juste ajouter `expire_in: never` et `artifacts: paths` sur le job existant.

---

## **TÂCHE E.2 — (Optionnel) Trigger benchmarks depuis axle-dev**

### Localisation
- `axle-dev/.gitlab-ci.yml`

### À faire

Ajouter un job optionnel qui trigger `axle-benchmarks` après `publish_binary`. Utile si tu veux que le bench se lance automatiquement à chaque push master sur `axle-dev`.

```yaml
trigger_benchmarks:
  stage: notify
  image: alpine:latest
  needs:
    - publish_binary
  before_script:
    - apk add --no-cache curl
  script:
    - |
      curl --request POST \
        --form "token=$AXLE_BENCHMARKS_TRIGGER_TOKEN" \
        --form "ref=main" \
        --form "variables[AXLE_COMMIT_SHA]=$CI_COMMIT_SHA" \
        "https://gitlab.com/api/v4/projects/$AXLE_BENCHMARKS_PROJECT_ID/trigger/pipeline"
  rules:
    - if: '$CI_COMMIT_BRANCH == "master"'
      when: manual  # ⬅️ manuel pour pas spammer si on push souvent
    - if: '$CI_COMMIT_TAG =~ /^v/'  # auto sur les release tags
```

**Recommandation** : `when: manual` pour les pushs master normaux. Tu cliques pour bench. Auto sur les tags de release.

### Variables à ajouter dans axle-dev
- `AXLE_BENCHMARKS_PROJECT_ID`
- `AXLE_BENCHMARKS_TRIGGER_TOKEN` (créé côté axle-benchmarks)

---

# 🌐 PHASE F — MODIFS `axle-website`

## **TÂCHE F.1 — `axle-website/.gitlab-ci.yml` pipeline trigger**

### Localisation
- `axle-website/.gitlab-ci.yml`

### À faire

Voir le plan dans `PLAN_BENCHMARK_PIPELINE.md` (qui devient ce document) — adapter pour fetch depuis `axle-benchmarks` au lieu de `axle-dev`.

```yaml
stages:
  - fetch
  - build
  - deploy

variables:
  # ID numérique du projet axle-benchmarks
  # AXLE_BENCHMARKS_PROJECT_ID: à mettre en CI variables

fetch_benchmarks:
  stage: fetch
  image: alpine:latest
  before_script:
    - apk add --no-cache curl jq unzip
  script:
    - mkdir -p src/lib/data
    - |
      # Si BENCH_JOB_ID est fourni (trigger depuis axle-benchmarks), fetch ce job précis
      # Sinon, fetch latest depuis main
      if [ -n "$BENCH_JOB_ID" ]; then
        echo "Fetching specific benchmark job $BENCH_JOB_ID"
        curl --location \
          --header "JOB-TOKEN: $CI_JOB_TOKEN" \
          --output benchmarks.zip \
          "https://gitlab.com/api/v4/projects/$AXLE_BENCHMARKS_PROJECT_ID/jobs/$BENCH_JOB_ID/artifacts"
      else
        echo "Fetching latest benchmark from main branch"
        curl --location \
          --header "JOB-TOKEN: $CI_JOB_TOKEN" \
          --output benchmarks.zip \
          "https://gitlab.com/api/v4/projects/$AXLE_BENCHMARKS_PROJECT_ID/jobs/artifacts/main/download?job=benchmark"
      fi
    - unzip benchmarks.zip
    - cp bench-output/results.json src/lib/data/
    - |
      if [ -d bench-output/flamegraphs ]; then
        mkdir -p static/flamegraphs
        cp bench-output/flamegraphs/*.svg static/flamegraphs/
      fi
  artifacts:
    paths:
      - src/lib/data/
      - static/flamegraphs/
    expire_in: 1 day

build:
  stage: build
  image: node:20
  needs:
    - fetch_benchmarks
  cache:
    key: ${CI_COMMIT_REF_SLUG}
    paths:
      - node_modules/
  script:
    - npm ci
    - npm run build
  artifacts:
    paths:
      - build/

pages:
  stage: deploy
  image: alpine:latest
  needs:
    - build
  script:
    - mv build public
  artifacts:
    paths:
      - public
  rules:
    - if: '$CI_COMMIT_BRANCH == "main"'
    - if: '$CI_PIPELINE_SOURCE == "trigger"'
    - if: '$CI_PIPELINE_SOURCE == "pipeline"'
```

### Variables à ajouter dans axle-website (Settings → CI/CD)
- `AXLE_BENCHMARKS_PROJECT_ID`

### Validation
- Trigger manuel du pipeline → fetch artifact réussit
- Le `src/lib/data/results.json` apparaît
- Le build SvelteKit voit le fichier

---

## **TÂCHE F.2 — Page `/performance` côté SvelteKit**

### Localisation
- `axle-website/src/routes/performance/+page.svelte`
- `axle-website/src/routes/performance/+page.server.ts`
- `axle-website/src/lib/data/results.json` (fetched par CI)

### À faire

#### `+page.server.ts`

```typescript
import type { PageServerLoad } from './$types';
import { error } from '@sveltejs/kit';

export const prerender = true;

export const load: PageServerLoad = async () => {
    try {
        // Le JSON est copié par fetch_benchmarks dans src/lib/data/
        const results = await import('$lib/data/results.json');
        return { results: results.default };
    } catch (e) {
        // Si pas de données (premier build), afficher placeholder
        return { results: null };
    }
};
```

#### `+page.svelte`

Sections du dashboard (top → bottom) :

##### 1. **Header**
- Titre "Performance"
- Métadonnées : 
  - Commit Axle testé (lien vers GitLab)
  - Date du run
  - Host info (CPU model, OS)
  - Lien vers le pipeline qui a produit ces données

##### 2. **Vue d'ensemble**
4 cards :
- Total benchmarks (8)
- Total variants tested (88)
- Successful runs (X / Y)
- Total bench duration

##### 3. **Comparaison multi-langage** (LA vue principale)

Pour chaque benchmark `multi-lang`, afficher un grouped bar chart :

**Layout** : 3 sub-charts côte-à-côte par benchmark :
- **Compile time** (lower better)
- **Exec time** (lower better)  
- **Binary size** (lower better)

**Chaque sub-chart** : grouped bar avec 3 langages (Axle, C++, Rust) × 4 opt levels.

**Couleurs** :
- Axle : couleur primary du site
- C++ : neutre
- Rust : neutre

**Outil graphique** : **uPlot** (très perf, bon pour beaucoup de bars) OU **Chart.js** (plus simple).

##### 4. **Section Axle-only**

Pour les benchs `micro/`, afficher juste les 4 opt levels d'Axle. Format plus compact.

##### 5. **Flame graphs**

Liste des SVG dispos avec lazy-loading :
- Card par flamegraph
- Click → modal qui charge le SVG via `<object>` 
- Pas inline dans le DOM (peuvent faire 1 MB+)

##### 6. **Footer methodology**

Texte explicatif :
- "Benchmarks measured on GitLab CI shared runner. Variability ±5%."
- "Each variant runs hyperfine 50 times after 5 warmup runs."
- "All variants validated to produce identical output."
- Lien vers le repo `axle-benchmarks` pour reproduire

### Composants Svelte à créer

```
src/lib/components/performance/
├── BenchmarkCard.svelte         # un bench avec ses 3 sub-charts
├── ComparisonChart.svelte       # grouped bar chart multi-lang
├── AxleOnlyChart.svelte         # bar chart pour micro/
├── FlamegraphList.svelte        # liste des SVG avec modal
└── MetadataHeader.svelte        # info commit + host + date
```

### Validation
- Page render sans erreur en local : `npm run dev`
- Les graphs sont lisibles
- Responsive (testé sur mobile)
- Lighthouse Performance ≥ 85

### Pièges
- Le JSON peut être volumineux (8 benchs × 11 variants × 50 samples bruts). Vérifier que le build SvelteKit le bundle bien. Sinon, splitter par bench ou ne stocker que les médianes.
- Les SVG flamegraph : lazy-load impérativement.
- Si `results.json` n'existe pas (premier build), afficher un état "Coming soon" propre, pas une erreur.

---

## **TÂCHE F.3 — Pipeline trigger token**

### Localisation
- GitLab UI : `axle-website` → Settings → CI/CD → Pipeline trigger tokens

### À faire
1. Créer un token nommé "axle-benchmarks notification"
2. Copier le token
3. Le mettre dans `axle-benchmarks` Settings → CI/CD → Variables comme `AXLE_WEBSITE_TRIGGER_TOKEN`

### Validation
Test manuel via curl :
```bash
curl --request POST \
  --form "token=$TOKEN" \
  --form "ref=main" \
  "https://gitlab.com/api/v4/projects/<axle_website_id>/trigger/pipeline"
```
Doit créer un pipeline.

---

# 🔗 PHASE G — INTÉGRATION END-TO-END

## **TÂCHE G.1 — Test du flow complet**

### À faire

#### Test 1 : Push axle-dev/master → vérifier que axle binary est publié
1. Push une modif triviale sur `axle-dev/master`
2. Vérifier que le pipeline `axle-dev` réussit
3. Vérifier que l'artifact `axle-<sha>.zip` est dispo

#### Test 2 : Push axle-benchmarks/main → vérifier que le bench tourne
1. Push une modif triviale sur `axle-benchmarks/main`
2. Pipeline se déclenche
3. `fetch_axle_binary` fetch le binaire d'axle-dev avec succès
4. `benchmark` produit `results.json`
5. `notify_website` trigger axle-website

#### Test 3 : axle-website rebuild auto
1. Pipeline `axle-website` déclenché par le trigger
2. `fetch_benchmarks` récupère l'artifact d'axle-benchmarks
3. Build SvelteKit OK
4. Deploy GitLab Pages OK
5. `axle-lang.dev/performance` montre les nouvelles données

#### Test 4 : Trigger manuel depuis axle-dev
1. Sur `axle-dev/master`, déclencher manuellement `trigger_benchmarks` via UI GitLab
2. Vérifier que `axle-benchmarks` reçoit le trigger
3. Le bench tourne avec le commit Axle correct

#### Test 5 : Tag bench-deep
1. Sur `axle-benchmarks`, créer un tag `bench-deep-v0.1`
2. Vérifier que le pipeline tourne en mode "deep" (50 runs + flamegraphs)
3. Durée ≈ 30-60 min

### Validation
Tous les tests passent. Délai total push axle-dev → site updated < 30 min en mode quick.

### Pièges
- Si `notify_website` échoue avec 401 : vérifier le token
- Si `fetch_benchmarks` échoue avec 404 : vérifier que le job s'appelle bien `benchmark` (pas `bench`)
- Si `fetch_axle_binary` échoue : vérifier les permissions Job Token côté axle-dev

---

## **TÂCHE G.2 — Documenter le workflow**

### Localisation
- `axle-benchmarks/README.md` (étendre)
- `axle-benchmarks/docs/ci-workflow.md` (créer)

### À faire

Documenter pour les futurs contributeurs (et toi dans 6 mois) :

1. **Quand le bench tourne automatiquement** :
   - Push sur `axle-benchmarks/main` (toujours, mode quick)
   - Tag `bench-deep-vX.Y` (mode deep)
   - Trigger manuel depuis `axle-dev` après merge important

2. **Comment ajouter un nouveau bench** : voir `docs/adding-a-benchmark.md`

3. **Comment debug un bench qui plante en CI** :
   - Reproduire local : `runner --filter <name>`
   - Vérifier les outputs avec `--verbose`
   - Tester un seul langage : `--languages cpp`

4. **Comment update les compilateurs C++/Rust en CI** :
   - Modifier `.gitlab-ci.yml` `before_script`
   - Tester local avec un container Docker similaire

### Validation
- Un nouveau contributeur comprend le système en 15 min de lecture

---

# ✅ CRITÈRES DE SUCCÈS

À la fin de l'exécution :

- ✅ 3 repos GitLab : `axle-dev`, `axle-benchmarks`, `axle-website`
- ✅ Push sur `axle-benchmarks/main` déclenche les benchmarks
- ✅ Tag `bench-deep-*` lance le mode deep avec flamegraphs
- ✅ Le runner produit un `results.json` valide avec :
  - 5 benchs multi-lang (matmul, primes_sieve, string_concat, fibonacci, nbody)
  - 3 benchs Axle-only (ownership_chain, exception_polling, arena_alloc)
  - 2 flamegraphs (compile_target, runtime_target)
- ✅ Mesures à 4 opt levels d'Axle (`-O0` à `-O3`), 4 de C++, 3 de Rust
- ✅ Validation correctness inter-langage (outputs identiques)
- ✅ Hyperfine 50 runs (mode deep) ou 10 runs (mode quick)
- ✅ Multi-project trigger fonctionne : axle-benchmarks → axle-website
- ✅ Page `axle-lang.dev/performance` affiche les comparaisons
- ✅ Délai push → site updated < 30 min en mode quick
- ✅ Délai en mode deep < 90 min

---

# 🚫 HORS SCOPE (V2)

À traiter dans des plans ultérieurs :

- **Comparaison commit-à-commit** : timeline view montrant les 20 derniers benchs
- **Régression detection** : alertes si une mesure régresse > X%
- **Multi-platform** : Linux ARM, macOS, Windows
- **Runner dédié** pour mesures vraiment stables (variabilité < 1%)
- **Comparison vs binaires de référence** : binaires C++/Rust pré-compilés snapshotés
- **Stockage long-terme** dans une vraie DB pour historique
- **PR comments** : bot qui commente les PRs avec le delta perf
- **Profile-guided optimization** : utiliser les flamegraphs pour guider les opts du compilateur
- **`go` / `zig` / `swift` benchmarks** pour comparaison plus large

---

# 📚 RESSOURCES

- **hyperfine** : https://github.com/sharkdp/hyperfine
- **samply** : https://github.com/mstange/samply  
- **cargo-flamegraph** : https://github.com/flamegraph-rs/flamegraph
- **GitLab CI/CD docs** : https://docs.gitlab.com/ee/ci/
- **Multi-project pipelines** : https://docs.gitlab.com/ee/ci/pipelines/multi_project_pipelines.html
- **GitLab artifacts API** : https://docs.gitlab.com/ee/api/job_artifacts.html
- **GitLab Pipeline triggers** : https://docs.gitlab.com/ee/ci/triggers/
- **uPlot** (charts perf) : https://github.com/leeoniya/uPlot
- **Chart.js** : https://www.chartjs.org/
- **Computer Language Benchmarks Game** (inspiration des benchs) : https://benchmarksgame-team.pages.debian.net/benchmarksgame/

---

# 📝 CHECKLIST DE COMMITS PROPRES

Pour chaque tâche, le commit doit contenir :
1. Le code/config nouveau ou modifié
2. Les tests unitaires correspondants (si applicable)
3. La doc mise à jour (README, docs/, comments)
4. Aucun fichier temporaire ou généré (target/, node_modules/, *.zip, *.json de bench local)
5. Message de commit clair : `[bench-X.N] <action verb> <what>`

Exemples de bons messages :
- `[bench-A.1] Initialize axle-benchmarks repository structure`
- `[bench-B.2] Add primes_sieve multi-language benchmark`
- `[bench-C.3] Implement config.rs TOML parser with override merging`
- `[bench-D.1] Configure GitLab CI pipeline with quick/deep modes`

---

**Fin du document.** 🚀

Ce plan est exécutable phase par phase. Recommandation pour Claude Code : faire `A → B → C` en local d'abord (sans CI), valider que `runner` produit un JSON correct sur 1-2 benchs, puis enchaîner `D → E → F → G`.
