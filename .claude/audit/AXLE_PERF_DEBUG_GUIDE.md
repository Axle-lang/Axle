# Guide complet — Performance, Inspection LLVM et Debugging d'Axle

> **Public** : toi + Claude Code + tout contributeur Axle.
> **Portée** : tout ce qui permet de comprendre pourquoi un programme Axle
> compile/s'exécute d'une certaine façon, et comment investiguer quand
> quelque chose cloche.
>
> **Prérequis système** : `llvm` **21** (la version que `inkwell` exige — cf.
> `LLVM_SYS_211_PREFIX` dans `CLAUDE.md` ; un `opt`/`llc` d'une autre version lit le
> bitcode mais pas toujours les attributs récents), `clang`, `opt`, `llc`, `lli` dans
> `$PATH`. Sur macOS : `brew install llvm`. Sur Linux :
> `apt install llvm clang llvm-dev`. Sur Windows : WSL2 recommandé pour
> l'outillage d'analyse.

---

## Table des matières

**Partie I — Inspection du compilateur**

1. [Les flags d'inspection du CLI](#1-cli-state)
3. [Comprendre la sortie LLVM IR](#3-ir-reading)
4. [Comprendre la sortie assembleur](#4-asm-reading)
5. [Dump du HIR intermédiaire](#5-hir-dump)
6. [Dump de l'AST](#6-ast-dump)

**Partie II — Analyse de performance**

7. [Outils de mesure — `axle bench`, hyperfine, wrk, perf](#7-measurement)
8. [Profiling runtime — perf, callgrind, samply](#8-profiling)
9. [Flamegraphs — `axle profile`](#9-flamegraphs)
10. [Compteurs hardware — ce qu'ils veulent dire](#10-hw-counters)
11. [Comparaison Axle vs Rust/Zig sur un même benchmark](#11-comparison)

**Partie III — Debugging**

12. [Debugging du compilateur (côté Rust)](#12-debug-compiler)
13. [Debugging des programmes Axle compilés](#13-debug-axle-programs)
14. [GDB et LLDB avec des binaires Axle](#14-gdb-lldb)
15. [Valgrind et sanitizers](#15-valgrind-sanitizers)
16. [Quand LLVM verify échoue](#16-llvm-verify)
17. [Diagnostic des crashes runtime](#17-runtime-crashes)

**Partie IV — Workflow Claude Code**

18. [Prompts efficaces pour investigation perf](#18-claude-perf)
19. [Prompts efficaces pour bug compilateur](#19-claude-bug)
20. [Session-type "reproduction minimale"](#20-mrepro)

**Partie V — Annexes**

21. [Checklist d'optimisation connue](#21-opt-checklist)
22. [Anti-patterns à éviter](#22-antipatterns)
23. [Liens externes utiles](#23-links)

---

# Partie I — Inspection du compilateur

<a id="1-cli-state"></a>

## 1. Les flags d'inspection du CLI

`axle build` accepte `--emit=<kind>` avec neuf valeurs
(`cli_args.rs:15-36`) : `binary` (défaut), `llvm`, `llvm-raw`, `bitcode`, `asm`,
`object`, `hir`, `ast`, `header`. Plus `-O <0..3>`, `--timings`, `-v`,
`--target`, `--target-cpu`, `--target-features`, `--pie`, `--alloc-stats`,
`--incremental`, `--features`. Run `axle build --help` pour la liste à jour.

**Deux distinctions qui décident de ce que tu regardes** :

- `--emit=llvm-raw` sort l'IR **exactement comme codegen l'émet, avant toute
  passe LLVM** ; `--emit=llvm` sort l'IR **après** le pipeline. Les niveaux sous
  `-O2` font tourner `always-inline,mem2reg,sroa,early-cse,simplifycfg`
  (`axle_codegen/src/config.rs:192`), donc la memory-SSA que codegen émet
  volontairement (liaisons, compteurs, merges de `match`) a déjà été promue dans
  un `--emit=llvm`, même à `-O0`. Un audit qui compte des `alloca` doit dire
  lequel des deux il lit.
- Le **défaut de `-O` est 1**, pas 0 : `-O 0` ne fait tourner ni les transforms
  HIR ni le pipeline LLVM, et c'est le niveau auquel poser la question « est-ce
  qu'une optimisation est responsable ? ».

**Il n'y a pas de flag `-g`.** Les symboles de debug sont pilotés par la
variable d'environnement `AXLE_DEBUG_INFO` (`binary/linker/flags.rs:24`) : quand
elle est posée, le link garde `.symtab` (`--strip-debug` au lieu de
`--strip-all`, `linker.rs:340-341`) et, sur Windows, demande un `.pdb`
(`linker.rs:216-218`). C'est ce que `axle profile` pose lui-même
(`axle_bench/src/profile/windows.rs:34`). Il n'y a pas non plus de
`--no-strip` ni de `--sanitize`.

**Workflows courants** :

```bash
# IR LLVM après le pipeline de passes
axle build foo.axle --emit=llvm -o foo.ll

# IR LLVM tel que codegen l'émet, avant toute passe
axle build foo.axle --emit=llvm-raw -o foo.raw.ll

# Assembleur natif
axle build foo.axle --emit=asm -O3 -o foo.s

# HIR pretty-print (§5)
axle build foo.axle --emit=hir

# AST debug print
axle build foo.axle --emit=ast

# Binaire optimisé, symboles conservés
AXLE_DEBUG_INFO=1 axle build foo.axle -O3 -o foo

# Timings du pipeline
axle build foo.axle --timings

# Comptage d'allocations du programme produit (coûte du temps : ne pas
# chronométrer avec)
axle build foo.axle --alloc-stats
```

Les §3-§11 ci-dessous expliquent comment **lire** ces sorties.

---

<a id="3-ir-reading"></a>

## 3. Comprendre la sortie LLVM IR

### 3.1. Structure d'un fichier `.ll`

```llvm
; ModuleID = 'hello'
source_filename = "hello"
target datalayout = "..."
target triple = "x86_64-unknown-linux-gnu"

; ─── Type declarations ─────────────────────────────────
%TreeNode = type { ptr, ptr }          ; struct TreeNode { left, right }

; ─── External runtime declarations ─────────────────────
declare void @axle_refcount_increment(ptr)
declare void @__axle_stdlib_io_println(ptr)
declare ptr @axle_arena_allocate(i64)

; ─── User functions ────────────────────────────────────
define ptr @bottomUpTree(i32 %depth) {
entry:
  %d.alloca = alloca i32, align 4
  store i32 %depth, ptr %d.alloca
  %cmp = icmp sle i32 %depth, 0
  br i1 %cmp, label %then, label %else

then:
  %node = call ptr @axle_arena_allocate(i64 16)
  ret ptr %node

else:
  ; ... recursive case
  ret ptr %node2
}

define i32 @main() {
entry:
  ...
  ret i32 0
}
```

### 3.2. Lecture — points d'attention par priorité

#### 3.2.1. Vérifier les allocations

**Cherche** : `@malloc`, `@axle_arena_allocate`, `@axle_shared_alloc`, `alloca`.

- `alloca` = stack allocation. **Gratuit** (pointeur + offset). Super performant.
- `call @axle_arena_allocate(i64 N)` = arena. **~1-5 cycles** (bump de pointeur).
- `call @malloc(i64 N)` = heap général. **~50-200 cycles** (search freelist).
- `call @axle_shared_alloc(i64 N)` = heap refcounted. `malloc` + init de header 16B.

**Signal d'alarme** : `call @malloc` dans une boucle chaude sur un TreeNode alors que tu as écrit `arena TreeNode()`. Ça veut dire qu'escape analysis a escalé à heap. Un bug côté sema ou l'escape est légitime (le nœud est vraiment capturé).

#### 3.2.2. Vérifier les refcount

**Cherche** : `axle_refcount_increment`, `axle_refcount_decrement`.

Si ton code ne manipule **pas** explicitement des `shared<T>`, ces appels ne devraient **pas** apparaître. Si tu les vois sur chaque binding d'un `ArenaRef<T>` (par exemple quand tu affectes un champ), **c'est un bug** — l'arena ne devrait pas déclencher de refcount.

#### 3.2.3. Vérifier l'inlining

**Cherche** : les `call` avec des noms courts qui reviennent en boucle.

Exemple d'anti-pattern :
```llvm
loop:
  %t1 = call i32 @getLeft(ptr %node)    ; ← méthode courte non-inlinée
  %t2 = call i32 @getRight(ptr %node)
  ...
  br label %loop
```

Vs bien inliné (cible) :
```llvm
loop:
  %t1.ptr = getelementptr %TreeNode, ptr %node, i32 0, i32 0
  %t1 = load ptr, ptr %t1.ptr
  %t2.ptr = getelementptr %TreeNode, ptr %node, i32 0, i32 1
  %t2 = load ptr, ptr %t2.ptr
  ...
```

Les getter/setter triviaux **doivent** s'inliner, et le mécanisme est déjà là :
`hir_analyses::inline_decision` stampe `InlineHint::Always` sur tout corps
non-récursif, non-arena de ≤ 16 statements
(`INLINE_ALWAYS_STMT_THRESHOLD`, `axle_common/src/limits.rs:172`), et
l'`AlwaysInliner` de LLVM tourne dès `-O0`. Un getter non inliné n'est donc pas
un attribut manquant : c'est un corps qui a raté le stamp — regarder pourquoi
dans `inline_decision.rs`, pas ajouter un `alwaysinline` à la main.

#### 3.2.4. Vérifier les bounds checks

**Cherche** : `axle_panic_oob` (le symbole réel, `axle_common::abi::symbol::PANIC_OOB`), `@llvm.trap`, branches conditionnelles avant chaque `getelementptr`.

```llvm
; Anti-pattern : bounds check à chaque accès
%idx_ok = icmp ult i32 %i, %arr.len
br i1 %idx_ok, label %ok, label %panic
panic:
  call void @axle_panic_oob(i64 %i, i64 %arr.len)
  unreachable
ok:
  %elem = load i32, ptr %elem_ptr
```

Dans une boucle `for i in 0..arr.len`, LLVM devrait éliminer le check (invariant). Si tu le vois **dans** la boucle, il y a un problème :
- Soit ton IR ne montre pas assez d'info pour que LLVM conclue.
- Soit `arr.len` peut changer (mutation de l'array dans la boucle).
- Soit `-O` est trop bas (O0 ne fait pas ça).

Passer en `-O2` et regarder à nouveau. Si ça disparaît, c'était juste l'optim qui manquait.

#### 3.2.5. Vérifier les attributs de fonction

**Cherche** en fin de `.ll` : `attributes #0 = { ... }`.

Les attributs que **tu veux** voir sur les bonnes fonctions :
- `noinline` : jamais. Si tu en vois, investigue.
- `alwaysinline` : sur les accessors triviaux.
- `nounwind` : sur tout ce qui ne peut pas throw.
- `readnone` / `readonly` : sur les fonctions pures — permet massive optimisation.
- `noreturn` : sur `exit`, `panic`, `throw`.

Les manquer **prive LLVM d'informations** qu'il aurait exploitées.

### 3.3. Commandes utiles sur un `.ll`

```bash
# Faire tourner les passes d'optim et sortir le résultat
opt -O3 -S hello.ll -o hello-opt.ll

# Juste vérifier que l'IR est valide
opt -verify -S hello.ll -o /dev/null

# Voir les passes d'optim en action (verbose)
opt -O3 -debug-pass-manager hello.ll -o /dev/null 2>&1 | head -50

# Stats des passes (combien d'instructions avant/après)
opt -O3 -stats hello.ll -o /dev/null 2>&1

# Analyse du CFG (graphe de flow)
opt -dot-cfg hello.ll
# Génère .dot files → rendre avec graphviz :
dot -Tpng .main.dot -o cfg.png

# Diff avant/après une optim précise
opt -S -inline hello.ll -o after-inline.ll
diff hello.ll after-inline.ll | less
```

### 3.4. Ressource d'apprentissage

Le livre **"LLVM Essentials"** de Bhakar/Bhatia, ou la doc officielle du LangRef : https://llvm.org/docs/LangRef.html.

Pour commencer vite : lire 10-15 fichiers `.ll` produits par `axle build --emit=llvm` sur des programmes simples. L'IR devient familier en ~1 semaine d'exposition régulière.

---

<a id="4-asm-reading"></a>

## 4. Comprendre la sortie assembleur

L'asm est ce que le CPU voit vraiment. C'est le dernier rempart pour comprendre une perf.

### 4.1. Invocation

```bash
axle build --emit=asm -O3 hello.axle       # une fois les flags en place
# ou avec llc :
axle build --emit=bitcode hello.axle
llc -O3 -filetype=asm hello.bc -o hello.s
```

### 4.2. Lecture d'un fragment — que chercher

```asm
.globl bottomUpTree
bottomUpTree:
    push    rbp
    mov     rbp, rsp
    sub     rsp, 16
    ...
    call    axle_arena_allocate    ; ← allocation
    mov     qword ptr [rax], 0     ; ← init left pointer
    mov     qword ptr [rax+8], 0   ; ← init right pointer
    ...
    ret
```

### 4.3. Signaux concrets

#### 4.3.1. Trop de `mov` entre registres et stack

```asm
    mov     rax, qword ptr [rbp-8]   ; load from stack
    add     rax, 1
    mov     qword ptr [rbp-8], rax   ; store back
    mov     rax, qword ptr [rbp-8]   ; ← re-load ! anti-pattern
```

C'est de la **register pressure** ou un `-O0` non optimisé. En `-O2+`, les valeurs devraient rester en registre tant que possible.

#### 4.3.2. Appels de fonction inutiles

Recherche les `call` avec un nom de ta stdlib (ex: `call __axle_stdlib_io_println`). Chaque `call` coûte :
- Push/pop des registres callee-saved.
- Save/restore du frame pointer.
- Branch mispredict potentiel.

Si `println` est appelé **dans une boucle chaude**, et que c'est pour émettre 10 chars, tu perds ~80% du temps en overhead d'appel. **Bufferiser.**

#### 4.3.3. Instructions vectorielles (SIMD)

Cherche `vaddpd`, `vmulpd`, `vpaddq`, `xmm*`, `ymm*`, `zmm*`.

Sur un code compute-bound (mandelbrot, nbody), tu **veux** voir du SIMD. S'il n'y en a pas, LLVM n'a pas vectorisé. Causes courantes :
- Boucle avec un count pas connu à compile-time.
- Accès mémoire non-contigus.
- Dépendances de données (chaque itération utilise la précédente).
- Types non-alignés.

Le codegen est **déjà tuné sur le CPU hôte par défaut** (`get_host_cpu_name` /
`get_host_cpu_features`, `binary/object.rs:221-222`) ; `--target-cpu` et
`--target-features` servent à *écraser* ce défaut, typiquement pour un build
reproductible. Il n'y a pas de `-mcpu`. Si `-O3` ne vectorise toujours pas :
investigation plus profonde (la vectorisation sema est
`hir_passes/auto_vectorize`, gatée par `legality.rs`).

#### 4.3.4. Branches dans les boucles chaudes

Les `jne`, `je`, `jge` dans une boucle sont des **branches** que le CPU doit prédire. Une mauvaise prédiction coûte ~15 cycles. Dans un tight loop à 1 cycle/iter, une misprediction tous les 15 iters double le temps.

Solution : rendre la branche prévisible (trier les données d'abord, patterns stables), ou **branchless** (utiliser `cmov`, `sbb`, bit tricks).

### 4.4. Comparaison asm Axle vs Rust

Technique diablement efficace : écrire **le même algo** en Axle et Rust, sortir l'asm des deux, `vimdiff` ou `delta` pour comparer. Les différences **concrètes** sont plus parlantes que n'importe quel profiling.

```bash
axle build --emit=asm -O3 fib.axle   -o fib-axle.s
rustc          --emit=asm -O     fib.rs      -o fib-rust.s

delta fib-axle.s fib-rust.s
```

---

<a id="5-hir-dump"></a>

## 5. Dump du HIR intermédiaire

Le HIR est la représentation après sema. Si le codegen produit du code bizarre, **90% du temps le HIR contient déjà l'anomalie**. Mieux vaut le voir tôt.

### 5.1. Pretty-printer HIR — livré

Le HIR pretty-printer dédié vit dans `axle_sema::pretty::pretty_hir`
(`axle_sema/src/pretty/hir_dump/mod.rs:30`) et est branché sur
`axle build --emit=hir` (`axle_cli/src/pipeline/emit.rs:230`). Une ligne par statement,
une par expression, types rendus via `pretty_type` (`Array<i32>`,
`Point*`), opérateurs infix, ID `local#N` / `param#N` / `field#N`.

Exemple de sortie :

```
hir_program {
  types: [
    TypeId(0): Struct { name: "Point", fields: [x: i32, y: i32], implements: 0 ifaces },
  ],
  functions: [
    0: f {
      params: [n: i32 (Borrowed)]
      returns: i32
      body:
        let x : i32 = 7;
        return local#0;
    },
  ],
}
```

### 5.2. Invariants HIR à vérifier à l'œil

Quand tu lis un dump HIR, ces points attirent l'attention :

- **Toute expression a un `ty` résolu** — pas de `HirType::Unit` sur une expression qui devrait retourner quelque chose.
- **Tous les `Call` ont une `target` résolue** — pas de `HirCallTarget::Function(FunctionId(99999))` pointant vers l'inexistant.
- **`HeapAlloc` vs `ArenaAlloc` vs `StackAlloc`** — correspondance avec ta syntaxe source (`new`/`arena`/escape-promoted).
- **Les `Error` sont absents** — si tu vois un `HirExpr::Error`, sema a laissé passer quelque chose qu'il n'aurait pas dû.
- **Les `throws` sont propagés** — une fonction qui appelle une fn throwing devrait elle-même throws ou try-catch.

### 5.3. Snapshot HIR pour tests de régression

Technique très utile : `cargo insta` pour snapshot-tester les HIR :

```rust
#[test]
fn hir_snapshot_hello() {
    let source = include_str!("../samples/hello.axle");
    let (_, typed) =
        front::run_analysis_pipeline(source, "hello.axle", opt_level, &target_facts, &prof);
    insta::assert_snapshot!(axle_sema::pretty::pretty_hir(typed.hir.as_ref().unwrap()));
}
```

Résultat : `hir_snapshot_hello.snap` versionné. Tout changement d'architecture qui modifie le HIR produit est visible dans le diff git — **impossible à manquer en review**.

---

<a id="6-ast-dump"></a>

## 6. Dump de l'AST

Plus rarement utile que le HIR, mais parfois indispensable :
- Bug de parsing (certaines expressions mal interprétées).
- Ambigüité syntaxique (opérateurs, priorités).
- Désaccord entre ce que tu as écrit et ce que le parser a vu.

Aujourd'hui `{:#?}` sur `Program` fait l'affaire. C'est un flag de `build`, pas
de `check` — `axle check` n'accepte que `--target` et `--features` :

```bash
axle build --emit=ast hello.axle
```

**Trop verbeux** en pratique (chaque `Span` est imprimé en 5 lignes). Un pretty-printer AST plus compact serait bienvenu mais c'est rarement critique.

Pour investiguer le parser sans dump AST complet, **`axle_parser`
(`crates/1-frontend/axle_parser`) expose des tests** comme
`let tokens = tokenize(src)` → inspecter les tokens. Ça suffit généralement.

---

# Partie II — Analyse de performance

<a id="7-measurement"></a>

## 7. Outils de mesure

### 7.0. `axle bench` — le harnais intégré

Avant de sortir hyperfine, il y a `axle bench` (`axle_cli/src/commands/bench.rs`,
moteur `crates/6-tools/axle_bench/`) : il compile, chauffe, mesure, et sait
comparer aux mêmes sources écrites dans un autre langage.

```bash
# Balaye O0..O3 en une invocation (omettre -O)
axle bench prog.axle

# Un niveau, 30 runs mesurés après 5 de chauffe
axle bench prog.axle -O 3 --runs 30 --warmup 5

# Budget de temps plutôt qu'un nombre de runs
axle bench prog.axle --min-seconds 10

# Comparer à prog.cpp / prog.rs posés à côté
axle bench prog.axle --compare cpp,rust

# Rapport structuré
axle bench prog.axle --format json --output report.json
```

`--compare` lit `<stem>.cpp` / `<stem>.rs` à côté de l'entrée et saute avec un
avertissement si le compilateur ou la source manque. `--min-seconds` calibre le
nombre de runs sur les timings de chauffe (plafonné à 5000).

### 7.1. hyperfine — pour comparer des binaires déjà construits

```bash
cargo install hyperfine
# ou : brew install hyperfine / apt install hyperfine
```

**Usage** :

```bash
hyperfine --warmup 3 --runs 20 \
    './program-axle' \
    './program-rust' \
    './program-zig'
```

Sortie :

```
Benchmark 1: ./program-axle
  Time (mean ± σ):      124.3 ms ±   3.2 ms
  Range (min … max):    119.8 ms … 131.4 ms    20 runs

Benchmark 2: ./program-rust
  Time (mean ± σ):      156.1 ms ±   2.1 ms
  Range (min … max):    153.0 ms … 160.7 ms    20 runs

Summary
  './program-axle' ran
    1.26 ± 0.04 times faster than './program-rust'
```

**Bonnes pratiques** :
- Toujours `--warmup 3` minimum (éviter cold cache).
- `--runs 20+` pour stats significatives.
- Fermer les autres applications pendant le bench.
- Ventilation CPU constante (pas de throttling).
- Si variance > 5%, investiguer (autre process, I/O).

### 7.2. `time` et `/usr/bin/time` (POSIX)

Version minimale :

```bash
time ./program
```

Version riche (`/usr/bin/time -v` sur Linux) :

```bash
/usr/bin/time -v ./program
```

Donne **peak memory (RSS), page faults, context switches, I/O waits**. Utile pour profiler mémoire sans outil plus lourd.

### 7.3. Benchmark compilateur vs benchmark runtime

**Attention à distinguer** :
- `hyperfine 'axle build foo.axle'` mesure la **compilation**.
- `hyperfine './foo'` mesure l'**exécution** du binaire produit.

Ce sont **deux worlds différents**. Un binaire rapide peut sortir d'un compilateur lent (typiquement Rust), et vice versa.

### 7.4. wrk pour HTTP

Le dépôt porte déjà un serveur de charge TCP cross-langage sous
`tests/http_server/` (`server.axle` + `server.c` / `server.rs` / `server_win.c`,
pilotés par `driver.rs` et `linux.sh` / `windows.sh` — voir son `README.md`).
Pour un serveur ad hoc :

```bash
wrk -t8 -c100 -d30s --latency http://localhost:8080/
```

- `-t8` : 8 threads client.
- `-c100` : 100 connexions concurrentes.
- `-d30s` : pendant 30s.
- `--latency` : distribution P50/P95/P99.

Sortie type :

```
Running 30s test @ http://localhost:8080/
  8 threads and 100 connections
  Thread Stats   Avg      Stdev     Max   +/- Stdev
    Latency     1.23ms    2.10ms  42.00ms   95.00%
    Req/Sec    10.5k     1.2k    15.3k    71.00%
  Latency Distribution
     50%    1.10ms
     75%    1.43ms
     90%    1.92ms
     99%    8.50ms
  2_512_412 requests in 30.00s
  Requests/sec:  83_747
  Transfer/sec:      9.87MB
```

**Métriques à regarder** :
- **Req/Sec** : débit.
- **P99 latency** : expérience utilisateur. Un serveur à 100k req/s avec P99 = 500ms est souvent pire qu'à 50k req/s avec P99 = 5ms.
- **Stdev** : si haute, le serveur a des pauses (GC, lock contention, I/O stalls).

### 7.5. Autres outils HTTP

- **`hey`** : plus simple que wrk, Go-based. `hey -n 10000 -c 100 http://localhost:8080/`.
- **`bombardier`** : encore plus rapide, Go-based. `bombardier -c 100 -d 30s http://localhost:8080/`.
- **`k6`** : JavaScript-scripté, pour scénarios réalistes (login → browse → logout). Meilleur pour tests réalistes.

---

<a id="8-profiling"></a>

## 8. Profiling runtime

### 8.1. `perf` sur Linux

L'outil gold standard. Demande `sudo` pour les compteurs hardware (ou `echo -1 > /proc/sys/kernel/perf_event_paranoid`).

**Sample profiling** :

```bash
# Record
perf record -F 999 --call-graph dwarf ./program

# Report (TUI interactive)
perf report

# Ou rapport non-interactif :
perf report --stdio | head -50
```

Sortie :

```
# Overhead  Command  Shared Object      Symbol
# ........  .......  .................  .........................
#
    42.15%  program  program            [.] bottomUpTree
    18.44%  program  program            [.] axle_arena_allocate
     9.01%  program  program            [.] checkTree
     5.33%  program  libc.so.6          [.] __memset_avx2
     ...
```

**Lecture** :
- **Symbol** : quelle fonction consomme.
- **Overhead** : pourcentage du temps total.
- Les 3-5 premiers symboles représentent souvent 70-80% du temps.
- `[.]` = user code, `[k]` = kernel.

### 8.2. Pour que `perf` ait des noms de fonction lisibles

Le binaire doit garder ses symboles. Par défaut le link passe `--strip-all` ;
poser `AXLE_DEBUG_INFO` bascule sur `--strip-debug`, qui conserve `.symtab`
(`binary/linker.rs:340-341`) :

```bash
AXLE_DEBUG_INFO=1 axle build foo.axle -O3 -o foo
```

Sans ça, `perf` affiche des adresses hex anonymes — quasi inutilisable.
(`axle profile` pose la variable lui-même, il n'y a rien à faire.)

Vérification :

```bash
file ./program
# cible : "with debug_info, not stripped"

nm ./program | head
# doit lister les symboles des fonctions
```

### 8.3. `samply` — alternative cross-platform

Sur macOS/Windows/Linux :

```bash
cargo install samply

samply record ./program
# → ouvre un profiler interactif dans le navigateur
```

Interface identique au Firefox Profiler, très agréable à utiliser. **Recommandé** sur macOS où `perf` n'existe pas nativement.

### 8.4. Callgrind (valgrind) — précis mais lent

```bash
valgrind --tool=callgrind ./program
# → produit callgrind.out.<pid>

# Lecture via KCachegrind (GUI) ou
callgrind_annotate callgrind.out.* | head -30
```

**Avantages** :
- Comptages **exacts** d'instructions (pas du sampling).
- Call graph complet.
- Cache simulation possible.

**Inconvénients** :
- ~20-50x plus lent que natif. Garder pour des runs courts.

### 8.5. Quand utiliser quoi

| Situation | Outil |
|-----------|-------|
| "Où je passe mon temps ?" (vue générale) | `perf record` + `perf report` ou `samply` |
| "Pourquoi cette fonction précise est lente ?" | `perf annotate` ou `callgrind` |
| "Quels appels me coûtent ?" | `perf record --call-graph` + flamegraph (§9) |
| "Cette fonction fait-elle bon usage du cache ?" | `perf stat -d` (§10) ou `valgrind --tool=cachegrind` |
| "Mon programme stalle sur I/O ?" | `strace -c` ou `perf trace` |
| "C'est la lock contention ?" | `perf lock` |

---

<a id="9-flamegraphs"></a>

## 9. Flamegraphs

Représentation visuelle des callstacks agrégés. **Le meilleur outil** pour "où passe le temps" sur du code complexe.

### 9.0. `axle profile` — le chemin intégré

```bash
axle profile prog.axle                      # → prog.svg
axle profile prog.axle -O 3 --frequency 999 -o out.svg --timeout 60
```

Compile, lance sous `perf record`, replie les stacks et écrit le SVG
(`axle_cli/src/commands/profile.rs`, moteur `axle_bench/src/profile/linux.rs`).
Il pose `AXLE_DEBUG_INFO` lui-même, donc les symboles sont là sans réglage.
**Linux + perf uniquement** ; le chemin Windows
(`axle_bench/src/profile/windows.rs`) passe par un `.pdb`. Les sections
ci-dessous restent utiles quand tu veux piloter `perf` à la main (differential
flamegraphs, options de record particulières).

### 9.1. Génération manuelle

```bash
# Install
cargo install flamegraph
# ou Brendan Gregg's scripts :
git clone https://github.com/brendangregg/FlameGraph
```

```bash
# Sur Linux :
cargo flamegraph -- ./program
# → flamegraph.svg

# Ou à la main :
perf record -F 999 --call-graph dwarf ./program
perf script | FlameGraph/stackcollapse-perf.pl | FlameGraph/flamegraph.pl > fg.svg

# Ouvrir :
firefox fg.svg
```

### 9.2. Lecture

- **Axe X** : largeur = temps passé dans la fonction (+ ses callees).
- **Axe Y** : profondeur de stack (main en bas, les callees au-dessus).
- **Couleurs** : rouge/jaune (hot), bleu/vert (cold) — mais parfois arbitraires.
- **Click** : zoom sur une branche.

**Cherche les "plateaux"** : fonctions qui apparaissent comme de larges rectangles à faible hauteur. Ce sont les **hot leaves** — là où le CPU passe réellement son temps.

### 9.3. Interprétation d'un flamegraph Axle typique

Sur binarytrees idéal, tu devrais voir :

```
main (100%)
  ↳ buildTree (80%)
      ↳ axle_arena_allocate (45%)   ← hot leaf, normal
      ↳ [récursion] (35%)
  ↳ checkTree (20%)
      ↳ [récursion] (18%)
```

**Si `axle_arena_allocate` est > 60%** : soit le bench pénalise plus que prévu l'alloc, soit l'arena est mal implémentée (lock contention ?).

**Si une `axle_refcount_*` apparaît large** : bug — l'arena ne devrait pas déclencher de refcount.

### 9.4. Differential flamegraphs

Compare deux profils pour voir **ce qui a changé** :

```bash
# Avant optim
perf record -o perf-before.data ./program
perf script -i perf-before.data | stackcollapse-perf.pl > before.collapsed

# Après optim
perf record -o perf-after.data ./program
perf script -i perf-after.data | stackcollapse-perf.pl > after.collapsed

# Diff
difffolded.pl before.collapsed after.collapsed | flamegraph.pl > diff.svg
```

Rouge = plus de temps qu'avant, bleu = moins. **Immédiatement évident** si ton optim a bien eu l'effet voulu.

---

<a id="10-hw-counters"></a>

## 10. Compteurs hardware

`perf stat` donne un pulse immédiat sur ce qui limite la perf.

### 10.1. Usage

```bash
perf stat -d ./program

# Plus détaillé :
perf stat -d -d -d ./program
```

### 10.2. Métriques clés et leur signification

```
 Performance counter stats for './program':

          1,234.56 msec task-clock                #    0.999 CPUs utilized
                10      context-switches          #    0.008 K/sec
                 2      cpu-migrations            #    0.002 K/sec
             2,345      page-faults               #    0.002 M/sec
     4,567,890,123      cycles                    #    3.700 GHz
     9,876,543,210      instructions              #    2.16  insn per cycle  ← IPC
         1,234,567      branches                  #    1.000 M/sec
            23,456      branch-misses             #    1.90% of all branches
            45,678      cache-misses              #   15.23% of all cache refs
     1,234,567,890      L1-dcache-loads
           234,567      L1-dcache-load-misses     #    0.02% of all L1-dcache accesses
       100,000,000      L1-icache-loads
         1,234,567      L1-icache-load-misses

       1.235678901 seconds time elapsed
```

**Indicateurs et leur lecture** :

- **IPC (instructions per cycle)** :
  - < 0.5 : très mauvais, CPU stalle sur mémoire ou dépendances.
  - 0.5-1.5 : normal pour du code branchy.
  - 1.5-3 : bon code optimisé.
  - 3-4 : excellent, pleinement vectorisé.
  - **Si IPC bas sur code compute-bound → mémoire limite**.

- **Branch misses** :
  - < 2% : OK.
  - 2-5% : quelques branches mal prédites.
  - > 5% : gros problème. Indicateur d'algorithme avec branches imprévisibles (ex: tri sur données aléatoires → beaucoup de mispredicts).

- **Cache misses (L1-dcache)** :
  - < 1% : accès parfaitement locaux.
  - 1-5% : normal.
  - > 5% : accès mémoire éparpillés. Vérifier le layout des structures (AoS vs SoA).

- **Page faults** :
  - **Majeurs** > 0 pendant un run : ton programme thrashe. Mauvais signe.
  - Mineurs normaux au démarrage (initialisation lazy de la heap).

### 10.3. Comparer deux versions

```bash
# Baseline
perf stat -o baseline.txt ./program-v1
# Après optim
perf stat -o optim.txt ./program-v2

diff baseline.txt optim.txt
```

**Si** IPC augmente et cycles baisse : ton optim marche.
**Si** instructions baisse mais cycles reste pareil : LLVM a réduit le code mais le bottleneck est ailleurs (mémoire).

---

<a id="11-comparison"></a>

## 11. Comparaison Axle vs Rust/Zig sur un même benchmark

Workflow reproductible pour produire une comparaison défendable.

### 11.1. Setup du répertoire

```
bench-axle/
├── binarytrees/
│   ├── axle/
│   │   └── main.axle
│   ├── rust/
│   │   ├── Cargo.toml
│   │   └── src/main.rs
│   ├── zig/
│   │   └── main.zig
│   ├── c/
│   │   └── main.c
│   ├── build.sh       # compile toutes les versions
│   ├── bench.sh       # hyperfine compare
│   └── verify.sh      # s'assure que les sorties sont identiques
```

### 11.2. `build.sh`

```bash
#!/usr/bin/env bash
set -euo pipefail

# Build each implementation at equivalent optim level.
(cd axle && axle build -O3 main.axle -o ../axle-bin)
(cd rust && cargo build --release && cp target/release/binarytrees ../rust-bin)
(cd zig  && zig build-exe -OReleaseFast main.zig -femit-bin=../zig-bin)
(cd c    && clang -O3 -march=native main.c -o ../c-bin)

echo "All built ✓"
```

### 11.3. `verify.sh` — critique

```bash
#!/usr/bin/env bash
set -euo pipefail

INPUT=18
EXPECTED=$(./c-bin $INPUT)

for bin in axle-bin rust-bin zig-bin; do
    actual=$(./$bin $INPUT)
    if [ "$actual" != "$EXPECTED" ]; then
        echo "FAIL: $bin produced different output from c-bin"
        diff <(echo "$actual") <(echo "$EXPECTED")
        exit 1
    fi
done
echo "All outputs identical ✓"
```

**Ne jamais skipper cette étape.** Un bench où Axle est 10x plus rapide parce qu'il optimise un `return early` erroné à cause d'un bug sema n'est pas une victoire — c'est une régression silencieuse.

### 11.4. `bench.sh`

```bash
#!/usr/bin/env bash
hyperfine \
    --warmup 5 --runs 30 --export-markdown result.md \
    --prepare 'sync; sleep 0.5' \
    './axle-bin 18' \
    './rust-bin 18' \
    './zig-bin 18' \
    './c-bin 18'

cat result.md
```

### 11.5. Publier le résultat — honnêteté

Quand tu publies :
- **Commit tout le setup** dans un repo public.
- **Hardware détaillé** : CPU exact, RAM, OS, toolchain versions.
- **Commande exacte** utilisée.
- **Résultats bruts** (pas juste la moyenne).

Exemple de tableau publiable :

```markdown
## binarytrees (N=18)

Hardware: AMD Ryzen 9 7950X, 32 GB DDR5-5600, Ubuntu 24.04
Toolchains: axle <version>, rustc <version>, zig <version>, clang <version>

| Language   | Time (mean)  | Stdev    | vs Axle |
|------------|--------------|----------|---------|
| Axle       | 480 ms       | ±3 ms    | 1.00x   |
| Rust       | 720 ms       | ±5 ms    | 1.50x   |
| Zig        | 860 ms       | ±4 ms    | 1.79x   |
| C (gcc)    | 1,100 ms     | ±8 ms    | 2.29x   |

Reproducible: https://github.com/you/axle-benchmarks
```

**Ne jamais** arrondir agressivement ou omettre le stdev. La crédibilité > la punchline.

---

# Partie III — Debugging

<a id="12-debug-compiler"></a>

## 12. Debugging du compilateur (côté Rust)

### 12.1. Logging structuré avec `tracing` — **proposition, pas état actuel**

`tracing` / `tracing-subscriber` ne sont branchés que dans **`axle_lsp`**
(`crates/6-tools/axle_lsp/Cargo.toml:44-45`, init
`axle_lsp/src/logging.rs`, qui respecte `RUST_LOG`). Le reste du compilateur n'a
pas de subscriber : `RUST_LOG=axle_sema=debug axle build …` n'affiche rien
aujourd'hui. Ce qui existe côté `axle build` est `--timings` / `-v`
(`axle_cli/src/pipeline/profiling.rs`).

Ce qui suit décrit donc la **cible**, pas l'existant :

```rust
// Dans chaque crate :
use tracing::{debug, info, trace, warn};

// Dans axle_sema/src/hir_builder/mod.rs :
pub fn build_hir(ast: &Program, ...) -> ... {
    info!(num_decls = ast.declarations.len(), "starting HIR build");
    for decl in &ast.declarations {
        trace!(kind = ?decl.kind, "processing declaration");
        // ...
    }
    debug!("HIR build complete with {} functions", program.functions.len());
}
```

**Configuration CLI** :

```rust
// main.rs
tracing_subscriber::fmt()
    .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
    .init();
```

**Usage** :

```bash
RUST_LOG=axle_sema=debug,axle_codegen=trace axle build foo.axle
```

Tu vois **exactement** ce qui se passe à chaque étape. Crucial pour debug de compilateur.

### 12.2. Assertions et panic avec contexte

Les `unwrap()` cachés sont des time bombs. Quand un compilateur panique en prod, l'utilisateur voit :

```
thread 'main' panicked at 'called `Option::unwrap()` on a `None` value', src/lib.rs:123:45
```

Sans contexte, c'est inutile. **Patterns** :

```rust
// Mauvais :
let ty = ctx.lookup_type(name).unwrap();

// Mieux :
let ty = ctx.lookup_type(name)
    .expect("lookup_type: pass1_register should have registered all types");

// Encore mieux — retourner une erreur :
let ty = ctx.lookup_type(name)
    .ok_or_else(|| SemanticError::internal(format!(
        "type `{}` not registered at lowering time (pass1 bug?)",
        name
    )))?;
```

### 12.3. Tests unitaires avec snapshots

Pour chaque fichier `.rs` non-trivial du compilateur, **tests `#[cfg(test)] mod tests`** inline. Pour les passes qui produisent du HIR ou du IR, **snapshot tests** :

```rust
#[test]
fn snapshot_if_else_hir() {
    let source = r#"
        fn main() : void {
            if (true) { println("yes"); } else { println("no"); }
        }
    "#;
    let (_, typed) = pipeline::analyze(source, "test.axle").unwrap();
    insta::assert_snapshot!(pretty_print_hir(typed.hir.as_ref().unwrap()));
}
```

Premier run : crée le snapshot. Runs suivants : compare. Tout changement = diff visible. `cargo insta review` pour accepter/rejeter.

### 12.4. `dbg!()` — le macro sous-utilisé

```rust
let result = some_computation();
dbg!(&result);   // imprime variable=value avec le fichier:ligne
```

Meilleur que `println!` pour du debug ponctuel. Affiche le type et la valeur formatée.

### 12.5. Debugger le compilateur sous LLDB/GDB

```bash
cargo build  # version debug
rust-gdb --args target/debug/axle build foo.axle

(gdb) break axle_sema::hir_builder::build_with_ctx   # mod.rs:328
(gdb) run
(gdb) print ctx.errors
(gdb) step
```

`rust-gdb` (fourni avec Rust) améliore le pretty-printing des types Rust.

### 12.6. Quand le compilateur hangs / boucle infinie

```bash
# En 1er shell :
axle build foo.axle  # va se figer

# En 2e shell :
pidof axle
gdb --pid <pid>
(gdb) thread apply all bt
```

Tu vois la stack trace au moment du freeze. Souvent : récursion infinie dans un walker, ou lock contention.

---

<a id="13-debug-axle-programs"></a>

## 13. Debugging des programmes Axle compilés

### 13.1. Compiler en conservant les symboles

Il n'y a pas de flag `-g` : c'est la variable d'environnement `AXLE_DEBUG_INFO`
qui fait garder `.symtab` au link (`binary/linker.rs:340-341`), et sur Windows
demander un `.pdb` (`linker.rs:216-218`).

```bash
AXLE_DEBUG_INFO=1 axle build -O 0 foo.axle   # débogable
AXLE_DEBUG_INFO=1 axle build -O 2 foo.axle   # optimisé, symboles présents
                                             # (variables souvent optimisées out)
```

Sans elle, un debugger voit des adresses hex, pas des noms. Noter la limite :
c'est la **table de symboles** qui est conservée, pas un DWARF complet — il n'y
a pas d'émission de debug info de niveau source, donc `break foo.axle:42` et
`list` restent hors de portée (cf. §14.5).

### 13.2. Vérifier que le binaire a les symboles

```bash
file foo
# cible : ELF 64-bit LSB executable, ..., not stripped

# Liste les fonctions :
nm foo | head
```

### 13.3. `println` debugging

Classique mais efficace pour du premier niveau :

```axle
fn bottomUpTree(depth: i32) : ArenaRef<TreeNode> {
    println("bottomUpTree depth=" + depth.toString());
    // ...
}
```

Limites :
- Ralentit énormément dans des boucles chaudes.
- `println` Axle passe par la stdlib FFI, non-inliné → overhead visible.
- Modifie le comportement (moins de spawn, plus d'I/O).

### 13.4. Logging conditionnel

Axle n'a pas d'équivalent de `#[cfg(debug_assertions)]`. Workaround : une fonction `debug_log(msg: string)` qui no-op en release :

```axle
fn debug_log(msg: string) : void {
    // En dev : appelle println. En release : no-op compiled-out.
    println(msg);
}
```

**À terme** : proper `@Debug` annotation qui cond-compile.

### 13.5. Assertions runtime

À l'heure actuelle, Axle n'a pas de syntaxe d'assertion native. Wrapper manuel :

```axle
fn assert(cond: boolean, msg: string) : void {
    if (!cond) {
        println("ASSERT FAILED: " + msg);
        exit(1);
    }
}

fn foo(x: i32) : i32 {
    assert(x > 0, "x must be positive");
    return x * 2;
}
```

**À terme** : syntaxe native `assert cond, msg;` qui se compile en no-op en release.

---

<a id="14-gdb-lldb"></a>

## 14. GDB et LLDB avec des binaires Axle

Les binaires Axle sont **ELF/Mach-O standard** produits par LLVM. Tous les outils natifs marchent, à condition d'avoir `-g`.

### 14.1. GDB basique

```bash
gdb ./foo

(gdb) list main              # voir le source autour de main
(gdb) break main             # breakpoint sur main
(gdb) break foo.axle:42      # breakpoint ligne 42
(gdb) run                    # démarrer
(gdb) step                   # avancer d'une ligne (entre dans les fonctions)
(gdb) next                   # avancer d'une ligne (passe par-dessus les fonctions)
(gdb) continue               # continuer jusqu'au prochain breakpoint
(gdb) print x                # imprimer une variable
(gdb) backtrace              # stack trace
(gdb) frame 2                # aller à la frame 2
(gdb) info locals            # variables locales
(gdb) info args              # arguments de la fonction courante
```

### 14.2. Noms de fonction après mangling

Les fonctions Axle ont des noms potentiellement manglés (ex: `TreeNode.insert` devient `TreeNode.insert` au niveau LLVM, mais un ctor sera `TreeNode.__ctor`). Quand tu mets un breakpoint :

```
(gdb) break TreeNode.__ctor     # ctor
(gdb) break bottomUpTree        # fn libre
(gdb) info functions            # liste toutes les fonctions, utile pour trouver le nom exact
```

### 14.3. LLDB — équivalent sur macOS/Linux

```bash
lldb ./foo

(lldb) b main
(lldb) r
(lldb) bt
(lldb) p x
(lldb) step
(lldb) continue
```

Interface similaire, plus moderne sur macOS.

### 14.4. TUI visuel

```bash
gdb --tui ./foo
```

Split screen : source en haut, commandes en bas. **Meilleure ergonomie** que le pur CLI.

Alternative : **vscode + extension CodeLLDB** pour debug graphique avec breakpoints cliquables.

### 14.5. Limite actuelle — pas de pretty-printing pour types Axle

GDB/LLDB ne connaissent pas les types Axle. Un `ArenaRef<TreeNode>` apparaîtra comme `ptr` opaque. À terme, un plugin pretty-printer Python pour GDB serait un gros gain UX — mais c'est pour bien après la v1.

---

<a id="15-valgrind-sanitizers"></a>

## 15. Valgrind et sanitizers

### 15.1. Valgrind memcheck — détection fuites mémoire

```bash
valgrind --leak-check=full --show-leak-kinds=all ./program
```

**Ce qu'il détecte** :
- **Uninitialized reads** : lecture de mémoire non initialisée.
- **Invalid reads/writes** : hors bornes, use-after-free.
- **Leaked allocations** : mémoire allouée et jamais libérée.

**Limites** :
- Très lent (~10-50x slowdown).
- **Ne comprend pas les arenas custom**. Un `axle_arena_allocate` → `arena_reset` est vu comme fuite parce que valgrind ne suit pas le reset.

**Workaround** : instrumenter l'arena pour appeler `VALGRIND_MEMPOOL_*` macros :

```rust
// Dans axle_runtime/arena.rs
use crabgrind as cg;

pub fn arena_allocate(size: u64) -> *mut u8 {
    let ptr = /* bump */;
    cg::memcheck::malloclike_block(ptr, size, 0, false);
    ptr
}

pub fn arena_reset(arena: &mut Arena) {
    for ptr in arena.allocated {
        cg::memcheck::freelike_block(ptr, 0);
    }
    arena.cursor = arena.start;
}
```

Valgrind comprend alors **vraiment** le pattern arena.

### 15.2. AddressSanitizer (ASan) — **non livré**

Plus rapide que valgrind (~2x slowdown vs 10-50x), **équivalent en détection**. Compilé directement dans le binaire. Il n'y a **aucun flag `--sanitize`** dans le CLI aujourd'hui ; ce qui suit décrit la forme visée :

```bash
# CIBLE, pas encore livré
axle build --sanitize=address foo.axle -o foo-asan
./foo-asan
```

Implémentation côté Axle : passer `-fsanitize=address` à `clang` lors du linking final (`configure_unix_linker`, `binary/linker.rs:293`).

**Détecte** : use-after-free, buffer overflow, use-after-scope, double-free.

### 15.3. UndefinedBehaviorSanitizer (UBSan) — **non livré**

Détecte les comportements indéfinis qui se glissent via l'IR. Même statut que §15.2 :

```bash
# CIBLE, pas encore livré
axle build --sanitize=undefined foo.axle
./foo
# → si overflow signed, division par 0, etc. : message détaillé
```

**Utile pour** : déboguer des crashes qui ne se reproduisent qu'en release (où UB se manifeste différemment).

### 15.4. ThreadSanitizer (TSan)

Axle a bien du threading réel (`spawn` → `Future<T>` sur un thread OS,
`synchronized` sur `parking_lot::RawMutex`, pool de workers d'offload) :

```bash
# CIBLE, pas encore livré
axle build --sanitize=thread foo.axle
./foo
# → détecte data races
```

Essentiel pour valider la soutenance "no data races by design".

### 15.5. Recommandation

- **Dev** : ASan activé en permanence (2x slowdown tolérable) — dès qu'il existe.
- **CI** : valgrind sur les samples critiques, ASan sur tous les tests.
- **Release** : aucun sanitizer.

En attendant les flags, le levier réel côté correction mémoire est le corpus
`cargo test -p axle_cli --test integration`, qui **compile ET exécute** : un
double-free y sort comme un mauvais code de sortie ou un SIGSEGV.

---

<a id="16-llvm-verify"></a>

## 16. Quand LLVM verify échoue

C'est le cauchemar classique du compilateur : "ton IR est invalide, LLVM refuse de le consommer".

### 16.1. Le message typique

```
llvm error: Argument value type does not match pointer operand type!
  %0 = load i32, ptr %ptr, align 4
```

ou :

```
Basic Block in function 'foo' does not have terminator!
label %merge:
```

### 16.2. Méthode pour isoler

**Étape 1** : sortir l'IR avant verify.

```bash
axle build --emit=llvm-raw foo.axle
# → l'IR tel que codegen l'a émis, avant toute passe
```

Note : la vérification du module se fait au **point d'étranglement de
l'émission**, `axle_codegen/src/binary/object.rs:243-245` — un `module.verify()`
juste avant le `write_to_file`, avec le commentaire qui dit pourquoi il est là
plutôt qu'en amont (`prepare_user_module` vérifie le chemin de compilation avant
ses passes, mais `ir_to_binary` et les `--emit=object|asm` nus le contournent).
Si le message vient de `module_verify_failed`, l'IR était invalide **avant** le
backend.

**Étape 2** : faire tourner verify manuellement sur une copie :

```bash
opt -verify -S foo.ll -o /dev/null 2>&1 | head -20
```

**Étape 3** : localiser la fonction fautive. Le message pointe vers une fonction et un bloc. Ouvre `foo.ll`, cherche la fonction.

**Étape 4** : retour au HIR. Souvent, le bug est en amont. Dump le HIR — et
dumper aussi l'IR **pré-passes** pour savoir si c'est codegen ou une passe LLVM
qui a produit la forme invalide :

```bash
axle build --emit=hir foo.axle
axle build --emit=llvm-raw foo.axle
```

Cherche l'anomalie dans le HIR (§5.2). **La plupart des erreurs LLVM viennent d'un HIR incohérent.**

### 16.3. Erreurs classiques et leurs causes

| Erreur LLVM | Cause probable côté Axle |
|-------------|--------------------------|
| "Basic Block does not have terminator" | Un `stmt::lower_*` n'a pas émis de branch/return quand il fallait |
| "Argument type does not match" | Un cast manquant entre types différents (i32 ↔ i64, ptr ↔ ptr différents) |
| "Instruction does not dominate all uses" | Variable utilisée avant d'être stored (anti-pattern codegen) |
| "Unreachable basic block" | Block orphelin après un return / unreachable inséré sans cleanup |
| "Invalid type for llvm.dbg.declare" | Debug info mal formée |
| "Function return type does not match" | HIR dit i32, LLVM fn signature dit i64 ou autre |

### 16.4. Astuce anti-régression

Ajouter un test qui lance `opt -verify` sur l'IR produit pour chaque sample :

(La vérification est déjà faite par le kernel à chaque émission d'objet ; le test
ci-dessous reste utile pour couvrir les chemins qui n'émettent pas d'objet.)

```rust
#[test]
fn all_samples_produce_valid_ir() {
    for sample in glob::glob("tests/samples/compile_pass/**/*.axle").unwrap() {
        let path = sample.unwrap();
        let source = fs::read_to_string(&path).unwrap();
        let (_, typed) = pipeline::analyze(&source, path.to_str().unwrap()).unwrap();
        let ir = Compiler::new("test").compile_hir_to_ir_str(typed.hir.as_ref().unwrap()).unwrap();

        // Run opt -verify
        let mut cmd = Command::new("opt")
            .arg("-verify").arg("-S")
            .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped())
            .spawn().unwrap();
        cmd.stdin.as_mut().unwrap().write_all(ir.as_bytes()).unwrap();
        let out = cmd.wait_with_output().unwrap();

        assert!(out.status.success(), "IR invalid for {}:\n{}",
                path.display(), String::from_utf8_lossy(&out.stderr));
    }
}
```

Si un jour tu introduis un bug codegen qui produit de l'IR invalide, CI rouge immédiat.

---

<a id="17-runtime-crashes"></a>

## 17. Diagnostic des crashes runtime

### 17.1. Segfault (SIGSEGV)

**Causes courantes** :
- Null pointer dereference (suite à un ownership bug).
- Use-after-free (drop prématuré).
- Stack overflow (récursion infinie non bornée).
- Buffer overflow.

**Première étape** : run sous GDB/LLDB.

```bash
gdb ./foo
(gdb) r
# ... crash ...
(gdb) bt    # stack trace au moment du crash
(gdb) info registers
(gdb) list
```

`bt` montre **où** le crash a eu lieu. `list` montre le code source si symboles debug présents.

### 17.2. Stack overflow

Symptôme : `Segmentation fault` dans une récursion profonde.

```bash
# Augmenter la stack :
ulimit -s unlimited
./foo

# Si ça passe → c'était bien un stack overflow
```

**Fix Axle** : la récursion profonde est inhérente à binarytrees (depth=18 = 2^18 nœuds, mais la **récursion** n'est que depth = 18, ce qui est OK). Si tu atteins des milliers de niveaux, revoir l'algo.

### 17.3. Double free

Symptôme : `free(): invalid pointer` ou abort via `malloc_consolidate`.

**Cause Axle typique** : un `ArenaRef<T>` est promu en heap par escape analysis, puis drop automatique appelle `free` alors que l'arena reset le ré-utilise.

**Diagnostic** : ASan te dirait exactement où le premier free et le deuxième
free se sont produits — mais le flag n'existe pas encore (§15.2). En attendant :
`valgrind --leak-check=full ./foo`, et surtout le corpus
`cargo test -p axle_cli --test integration`, qui **compile et exécute** chaque
sample : un double-free y sort comme un mauvais code de sortie ou un SIGSEGV.
C'est le tripwire anti-double-free du dépôt.

```bash
cargo build -p axle_stdlib -p axle_runtime   # les deux staticlibs d'abord
cargo test -p axle_cli --test integration
valgrind --leak-check=full ./foo
```

### 17.4. Use-after-free

Symptôme variable : crash ou corruption silencieuse (données bizarres).

**Diagnostic ASan** :

```
==12345==ERROR: AddressSanitizer: heap-use-after-free on address 0x602000000010
READ of size 8 at 0x602000000010 thread T0
    #0 0x... in checkTree foo.axle:42
    #1 0x... in main foo.axle:60

0x602000000010 is located 0 bytes inside of 16-byte region [...]
freed by thread T0 here:
    #0 0x... in free
    #1 0x... in drop_tree foo.axle:55
```

Ligne **`freed by thread T0`** : où le free a eu lieu. Ligne **`READ of size 8`** : où tu as accédé ensuite.

### 17.5. Corruption mémoire silencieuse

Les pires. Symptôme : le programme donne de mauvais résultats sans crasher. Causes :

- Buffer overflow sans crash (écrit sur une autre struct).
- Race condition (deux threads modifient la même donnée).
- Bug compilateur (code généré ne correspond pas à l'intention HIR).

**Diagnostic** :
1. ASan pour buffer overflow.
2. TSan pour race conditions (dès que le flag existe).
3. Diffs entre HIR (`--emit=hir`) et IR **pré-passes** (`--emit=llvm-raw`) pour
   un bug codegen ; diff `--emit=llvm-raw` vs `--emit=llvm` pour incriminer une
   passe LLVM.

---

# Partie IV — Workflow Claude Code

<a id="18-claude-perf"></a>

## 18. Prompts efficaces pour investigation perf

Claude Code est puissant quand il a **le contexte précis**. Les prompts vagues produisent des réponses génériques. Les prompts ciblés produisent des réponses actionnables.

### 18.1. Pattern "évaluation perf d'un bench spécifique"

**Mauvais prompt** :
> "Pourquoi mon code Axle est lent ?"

**Bon prompt** :
> "Voici le flamegraph SVG pour binarytrees (N=18) : [fichier]. Le temps total est 1250ms. J'attendais ~500ms d'après les données sur programming-language-benchmarks. `axle_arena_allocate` apparaît comme 35% du temps — est-ce normal ? Regarde aussi le .ll à [fichier] et dis-moi si l'inlining de cette fonction est fait ou pas."

Ce prompt donne à Claude :
- Un contexte chiffré (1250ms observé, 500ms attendu).
- La localisation du bottleneck.
- Les artefacts à examiner (flamegraph + IR).
- Une question précise.

### 18.2. Pattern "comparer deux versions"

> "J'ai deux versions d'un sort algo en Axle. Version A dans `sort-v1.axle`, version B dans `sort-v2.axle`. hyperfine donne :
> - A : 124 ± 3 ms
> - B : 156 ± 2 ms
>
> V2 est censée être plus rapide mais c'est l'inverse. Sort les fichiers, émets le IR LLVM des deux (`--emit=llvm`), compare et dis-moi d'où vient la régression."

Claude peut :
1. Lire les deux sources.
2. Faire le diff structurel.
3. Regarder les IR.
4. Pointer la différence.

### 18.3. Pattern "investigation d'un hot spot"

> "Profiler montre que `__axle_stdlib_io___string_concat` est 40% du temps sur [bench]. Voici le source Axle [fichier] et le IR [fichier]. Hypothèses :
> 1. Trop d'appels → fusionner les concats ?
> 2. Algo de concat sous-optimal côté Rust stdlib ?
> 3. Pas d'inlining → passer en `alwaysinline` ?
>
> Pour chaque hypothèse, propose une vérification empirique et un fix si validée."

### 18.4. Le workflow méta — "instrumente et itère"

Quand tu as un problème perf vague, plutôt que de demander "la réponse", demande de **construire un harness de mesure** :

> "Je veux comprendre si l'arena est vraiment le bottleneck. Écris-moi un petit programme Axle qui :
> 1. Alloue N nœuds en arena et calcule le temps total.
> 2. Alloue N nœuds en heap (`new`) et calcule le temps total.
> 3. Imprime le ratio.
>
> Ensuite, je veux voir si jemalloc change la donne : fais pareil mais en linkant avec jemalloc."

Avec ça, **tu** vas apprendre où le temps va. Claude t'aide à construire l'expérience, pas à donner un verdict.

---

<a id="19-claude-bug"></a>

## 19. Prompts efficaces pour bug compilateur

### 19.1. Pattern "reproduction minimale"

**Mauvais** :
> "Le compilateur crashe sur mon projet."

**Bon** :
> "Le compilateur panic avec 'called Option::unwrap() on a None value' en compilant [fichier de 300 lignes]. Peux-tu m'aider à trouver la reproduction minimale ? Commence par identifier quelle déclaration du fichier cause le crash en faisant du dichotomie (compile les 150 premières lignes, puis 75, etc.)."

Claude peut automatiser cette dichotomie.

### 19.2. Pattern "diagnostic avec stack trace"

> "Stack trace du panic :
> ```
> thread 'main' panicked at crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/method.rs:229:40:
> index out of bounds: the len is 3 but the index is 4
> stack backtrace:
>    0: ...
>    7: axle_sema::hir_builder::expr::calls::resolve_method
>    8: axle_sema::hir_builder::expr::calls::method_call
> ```
>
> Voici le fichier qui reproduit : [fichier]. Voici le code de `method.rs:229` : [extrait]. Analyse ce qui se passe : pourquoi l'index 4 est utilisé alors que la len est 3 ?"

Claude a **tout** pour raisonner : trace, code, input. Il peut pointer la cause exacte.

### 19.3. Pattern "comparaison HIR/IR"

> "J'ai un bug : ce programme Axle [fichier] compile mais produit le mauvais résultat (attendu 42, obtenu 0).
>
> Voici le HIR : [fichier]. Voici l'IR LLVM : [fichier].
>
> Dis-moi si l'erreur est dans le HIR (bug sema) ou dans le IR (bug codegen). Pour ça, analyse la fonction `main` dans les deux."

### 19.4. Pattern "bug d'optimisation LLVM"

> "Mon programme donne le bon résultat en -O0 mais le mauvais en -O2. Le IR -O0 est [fichier1], le -O2 est [fichier2]. Le diff probable est une optim LLVM qui exploite un comportement indéfini de mon IR.
>
> Vérifie le IR -O0 pour tout signe d'UB : reads uninitialized, out-of-bounds pointer arithmetic, integer overflow sur des attributes `nsw`. Si tu trouves, dis-moi d'où vient le problème côté codegen."

### 19.5. Pattern "quand Claude doit aller chercher"

Quand le code impliqué est trop gros :

> "Le bug est dans `crates/2-sema/axle_sema/src/hir_passes/escape/`. Lis le dossier entièrement (`mod.rs`, `collector/`, `promoter.rs`, `seal.rs`, `arena/`). Ensuite regarde le test qui échoue dans `hir_passes/escape/tests.rs`. Explique-moi pourquoi ce test échoue après la modification [diff] que j'ai faite."

---

<a id="20-mrepro"></a>

## 20. Session-type "reproduction minimale"

Un workflow éprouvé pour isoler un bug. Demande de la discipline, paie en efficacité.

### 20.1. Objectif

Partir d'un fichier de 500 lignes qui crashe le compilateur → arriver à 15 lignes qui reproduisent le bug. Une fois atteint, **le fix est 10x plus facile**.

### 20.2. Étapes

**Étape 1 — Vérifier la reproduction** :

```bash
axle check bug.axle        # confirmation que ça plante
```

**Étape 2 — Supprimer moitié** :

Copier `bug.axle` → `bug-half.axle`, supprimer la moitié (ligne la moins critique en premier — imports, fonctions annexes). Lancer :

```bash
axle check bug-half.axle
```

- Si ça plante toujours : continuer la division sur cette moitié.
- Si ça passe : la cause était dans la moitié enlevée. Faire l'inverse.

**Étape 3 — Itérer** :

Chaque itération divise la taille par 2. Partant de 500 lignes → 9 itérations → ~1 ligne.

**Étape 4 — Nettoyer** :

Une fois la repro minimale trouvée (ex: 15 lignes) :
- Renommer les variables en `a`, `b`, `f`, `T` — rendre le code **aseptique**.
- Retirer tous les commentaires métier.
- Commenter chaque ligne qui **contribue** au bug.

Résultat type :

```axle
// Repro of bug: method call on a nullable field panics in hir_builder.
class A {
    x : B?,           // nullable field -- required
}
class B {
    fn ping() : void { println("p"); }
}
fn main() : void {
    let a : A = new A();
    a.x.ping();       // ← panic here: sema should reject, instead unwraps None
}
```

**C'est cette version** que tu utilises pour :
- Ouvrir une issue.
- Écrire un test de régression.
- Demander de l'aide à Claude Code.

### 20.3. Automatiser avec un script

```bash
#!/usr/bin/env bash
# bisect.sh : réduit un .axle qui fait crasher le compilateur.

FILE=$1
EXPECTED_ERROR=$2   # ex: "panicked at"

check() {
    axle check "$1" 2>&1 | grep -q "$EXPECTED_ERROR"
}

# Faut installer `creduce` ou `shrinkray` pour du bisect C-like.
# Pour .axle, un algo naïf par paquets de 10 lignes :

while true; do
    before_lines=$(wc -l < "$FILE")
    for start in $(seq 1 10 $before_lines); do
        sed "${start},$((start+9))d" "$FILE" > /tmp/trial.axle
        if check /tmp/trial.axle; then
            cp /tmp/trial.axle "$FILE"
            echo "reduced from $before_lines to $(wc -l < $FILE)"
            break
        fi
    done
    after_lines=$(wc -l < "$FILE")
    if [ "$before_lines" = "$after_lines" ]; then
        echo "no more reduction possible"
        break
    fi
done
```

Pas parfait mais donne un premier jet automatisé.

---

# Partie V — Annexes

<a id="21-opt-checklist"></a>

## 21. Checklist d'optimisation connue

Liste des optimisations à vérifier en priorité quand tu profiles un hot spot Axle. Classées par effort / gain.

Le catalogue vivant des leviers ouverts, avec le **fait manquant** qui bloque
chacun, vit dans [`../roadmap/optimisations.md`](../roadmap/optimisations.md) —
c'est là qu'on regarde avant d'ouvrir un chantier. Ce qui suit est la checklist
de *diagnostic* : ce qu'on vérifie sur un hot spot avant de conclure.

### À vérifier d'abord, sur le binaire qu'on mesure

- [ ] **Le niveau `-O`.** Le défaut est `1`. Comparer `-O 1` et `-O 3` avant toute conclusion.
- [ ] **Le tuning CPU.** Host-tuné par défaut ; un `--target-cpu` posé pour la reproductibilité désactive AVX2/AVX-512.
- [ ] **Le compte de gardes à `-O0`.** Une preuve sema perdue (bornes, non-négativité) se voit à `-O0` et se fait masquer par LLVM à `-O3`. Compter les gardes au bon niveau.
- [ ] **`--emit=llvm-raw` vs `--emit=llvm`.** Un `alloca` vu dans le second n'est pas le même signal que dans le premier.
- [ ] **`--alloc-stats`** pour savoir si le hot spot est du trafic d'allocation (mais ne pas chronométrer avec : il coûte un appel et deux atomiques par allocation).

### Déjà livré — ne pas re-proposer

- **Inlining des méthodes triviales** : `inline_decision` stampe `Always` à ≤ 16 statements, l'`AlwaysInliner` tourne dès `-O0`.
- **Strength reduction** : `hir_passes/strength_reduce.rs` (`x * 2^k`, `x * -(2^k)`, et `x / 2^k` → `ushr` / `x % 2^k` → masque sous preuve de non-négativité).
- **String interning** : `intern_cstring` / `interned_string` (`hir_codegen/expr/leaves/string_literal.rs`), globals en `Private`.
- **SIMD exposé côté Axle** : types vectoriels natifs (`i8x16`, `f64x4`, …) avec `splat` / `load` / `movemask` — la `HashMap` stdlib s'en sert pour son probe.
- **Auto-vectorisation** : `hir_passes/auto_vectorize` (map, zip-map, AXPY, réduction additive).
- **ICF + `--gc-sections` + internalisation** : voir `perf/linker/`.

### Leviers ouverts — chacun a son entrée dans `optimisations.md`

- [ ] **Escape analysis plus fine** (arène → stack généralisé) — `ALLOC_ROUTING` F2.
- [ ] **`match` dense en jump table** — `perf/codegen/PERF_CODEGEN_SWITCH_TABLE`, le plus rentable de la campagne codegen.
- [ ] **Devirtualisation** sur types scellés.
- [ ] **PRE / GVN inter-bloc** — `CSE_GVN` F6.
- [ ] **`!noalias` scopé** — bloqué sur un oracle d'alias absent, et un `!noalias` faux est un miscompile que `module.verify` ne voit pas.
- [ ] **Profile-Guided Optimization**.
- [ ] **Struct layout optimization** : reorder fields pour aligner sur cache lines.

---

<a id="22-antipatterns"></a>

## 22. Anti-patterns à éviter

Erreurs courantes qui font perdre des jours.

### 22.1. Benchmarking

- **Mesurer sur un build debug** (`-O0`) et tirer des conclusions → faux.
- **Un seul run** sans moyenne/stdev → variance masque le signal.
- **Pas de warmup** → premier run pénalisé par cold cache.
- **Background processes** actifs (Slack, browser, backups) → bruit ±20%.
- **Mesurer avec `AXLE_DEBUG_INFO` posé** → le binaire garde `.symtab`, ce qui n'est pas la forme livrée.
- **Comparer le mauvais chose** : `axle build` (compilation) vs `./bin` (exécution) sont deux métriques différentes.

### 22.2. Profiling

- **Profiler un `-O 0`** → des hot spots qui disparaissent en `-O 2`. (Inversement : **compter des gardes à `-O3`** cache une preuve sema perdue.)
- **Pas de symboles** (`AXLE_DEBUG_INFO` non posé, ou `axle profile` non utilisé) → flamegraph illisible.
- **Sampling frequency trop basse** → manquer des fonctions courtes chaudes.
- **Ne pas vérifier la validation** : un profile où le résultat final est faux n'enseigne rien.

### 22.3. Optimisation prématurée

- **Optimiser avant d'avoir profilé** : 90% du temps tu optimises le mauvais endroit.
- **Micro-optimisations** sur du code froid : gain invisible, maintenabilité dégradée.
- **Optimiser avant que le langage soit complet** : tu repaies la dette à chaque feature ajoutée.

### 22.4. Debugging

- **Ne pas reproduire** avant de fixer : tu fixes autre chose.
- **Fixer sans test** : ça revient dans 3 mois.
- **Croire que "ça marche sur ma machine"** : différence hardware, OS, toolchain.
- **Debugger en production** : ajouter `println`, redéployer, re-tester. Utiliser un environnement de repro local.

### 22.5. Claude Code spécifique

- **Prompts vagues** : "ça marche pas, fix". Claude peut seulement deviner.
- **Pas de contexte** : joindre les fichiers pertinents, les traces, les versions.
- **Ignorer les réponses partielles** : Claude peut pointer un aspect du problème ; utilise, itère.
- **Accepter la première solution** sans la valider. Toujours tester.

---

<a id="23-links"></a>

## 23. Liens externes utiles

### LLVM
- **LangRef** : https://llvm.org/docs/LangRef.html
- **Passes documentation** : https://llvm.org/docs/Passes.html
- **Optimization cookbook** : https://llvm.org/docs/CodingStandards.html

### Perf & profiling
- **Brendan Gregg's FlameGraph** : https://github.com/brendangregg/FlameGraph
- **perf examples** : https://www.brendangregg.com/perf.html
- **Systems Performance book (B. Gregg)** : référence absolue.

### Benchmarking
- **Benchmarks Game** : https://benchmarksgame-team.pages.debian.net/benchmarksgame/
- **Programming Language Benchmarks** : https://programming-language-benchmarks.vercel.app/
- **hyperfine docs** : https://github.com/sharkdp/hyperfine

### Compiler internals
- **Rust compiler dev guide** : https://rustc-dev-guide.rust-lang.org/ — référence pour apprendre comment rustc fait les choses.
- **Zig compiler source** : https://github.com/ziglang/zig — bien commenté, instructif.
- **Cranelift** : https://github.com/bytecodealliance/wasmtime/tree/main/cranelift — compilateur alternatif à LLVM, architecture moderne.

### Allocateurs
- **jemalloc** : https://jemalloc.net/
- **mimalloc** : https://github.com/microsoft/mimalloc
- **tcmalloc** : https://github.com/google/tcmalloc

### Livres (référence)
- **"Optimizing Software in C++"** — Agner Fog (gratuit) : optimisation pure CPU, très applicable à tout langage compilé.
- **"Crafting Interpreters"** — Robert Nystrom (gratuit) : excellent pour comprendre les bases d'un langage.
- **"Engineering a Compiler"** — Cooper & Torczon : référence académique.

---

## Annexe bonus — Cheat sheet ultra-compact

```bash
# ─── INSPECTION ────────────────────────────────────────
axle build --emit=llvm     foo.axle  # IR LLVM APRÈS les passes
axle build --emit=llvm-raw foo.axle  # IR LLVM AVANT toute passe
axle build --emit=asm      foo.axle  # assembleur
axle build --emit=bitcode  foo.axle  # bitcode
axle build --emit=object   foo.axle  # .o pré-link
axle build --emit=hir      foo.axle  # HIR pretty-print
axle build --emit=ast      foo.axle  # AST debug print
axle build --emit=header   foo.axle  # .h des exports extern "C"
axle build --timings       foo.axle  # timings par phase
axle build --alloc-stats   foo.axle  # tally d'allocations du programme
axle build -O 3            foo.axle  # binaire optimisé (défaut : -O 1)
AXLE_DEBUG_INFO=1 axle build foo.axle   # garde .symtab (pas de flag -g)

# ─── MEASURE ──────────────────────────────────────────
axle bench foo.axle                          # balaye O0..O3
axle bench foo.axle -O 3 --runs 30 --warmup 5
axle bench foo.axle --compare cpp,rust       # lit foo.cpp / foo.rs
axle bench foo.axle --format json --output r.json
hyperfine --warmup 3 --runs 20 './foo'
time ./foo
/usr/bin/time -v ./foo              # peak mem + page faults
wrk -t8 -c100 -d30s http://.../     # HTTP stress

# ─── PROFILE ──────────────────────────────────────────
axle profile foo.axle -O 3 -o foo.svg    # perf + flamegraph, Linux
perf record -F 999 --call-graph dwarf ./foo
perf report
perf stat -d ./foo
samply record ./foo                  # cross-platform

# ─── DEBUG ────────────────────────────────────────────
gdb ./foo                            # interactif
rust-gdb --args target/debug/axle build foo.axle   # debug le compilateur
lldb ./foo                           # macOS / Linux
valgrind --leak-check=full ./foo
# (pas de --sanitize dans le CLI : voir §15.2)

# ─── IR INVESTIGATION ─────────────────────────────────
opt -verify -S foo.ll -o /dev/null
opt -O3 -S foo.ll -o foo-opt.ll
opt -O3 -stats foo.ll -o /dev/null 2>&1
llc -O3 -filetype=asm foo.bc -o foo.s

# ─── RUST COMPILER DEBUG ──────────────────────────────
RUST_BACKTRACE=full axle build foo.axle
cargo test -p axle_sema test_name -- --nocapture
# RUST_LOG n'agit que sur axle_lsp (seul crate avec un subscriber tracing)

# ─── COMPARE AXLE vs RUST ─────────────────────────────
axle build --emit=asm -O 3 foo.axle     -o foo-axle.s
rustc      --emit=asm -O   foo.rs       -o foo-rust.s
delta foo-axle.s foo-rust.s
```

---

*Ce document évolue. Dès qu'un nouvel outil ou une nouvelle technique
devient utile dans ton workflow, ajoute-le ici. Ce fichier doit être
la référence unique pour tout ce qui concerne l'investigation perf
et le debugging dans l'écosystème Axle.*
