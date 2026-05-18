# Migration `axle_stdlib` Rust→Axle : audit, architecture cible, plan

**Auteur** : analyse de code  
**Date** : 18 mai 2026  
**Statut** : design doc — aucune implémentation dans ce ticket  
**Scope** : `axle_stdlib`, `axle_runtime`, et tout ce qui touche au pont FFI

---

## §0 Préambule

### 0.1 Sources lues (par ordre de criticité)

**Stdlib natifs Rust** — lus intégralement ou partiellement :
- `axle_stdlib/native/mod.rs` (déclaration des groupes)
- `axle_stdlib/native/handles.rs` (gestion handles `i64` opaques + `with_or_raise`)
- `axle_stdlib/native/errors.rs` (`AxleError`, `AxleResult<T>`, `msg::*`)
- `axle_stdlib/native/collections/generic/{hashmap,arraylist,hashset}.rs` (générateurs `paste!` mono-T)
- `axle_stdlib/native/concurrent/{atomics,locks,threads,channels,latch}.rs`
- `axle_stdlib/native/text/{text,boxing,checksum,escape,hashing,regex,json,uuid,version,encoding,csv,url}.rs`
- `axle_stdlib/native/io/{file,buffered,scanner,path,streams}.rs`
- `axle_stdlib/native/numeric/{math,random}.rs`
- `axle_stdlib/native/system/{system,process,env,sysinfo,log,cli}.rs`
- `axle_stdlib/native/net/{socket,http,dns,inet,timeout}.rs`
- `axle_stdlib/native/time/{time,datetime}.rs`
- `axle_stdlib/native/core/{ascii,bits,checks,util}.rs`
- `axle_stdlib/native/lang/mod.rs`

**Stdlib Axle** :
- `axle_stdlib/axle/prelude.toml`
- `axle_stdlib/axle/collections/collections.axle`
- `axle_stdlib/axle/numeric/{math,random}.axle`
- `axle_stdlib/axle/core/{ascii,bits,checks,util}.axle`
- `axle_stdlib/axle/io/{io,path}.axle`
- `axle_stdlib/axle/text/*.axle` (15 fichiers)
- `axle_stdlib/axle/lang/lang.axle`

**Runtime Rust** intégralement :
- `axle_runtime/src/{lib,marshal,ffi,arena,refcount,exception,thread,mutex,memory}.rs`
- `axle_runtime/native/{console,lang}.rs`
- `axle_runtime/axle/{lang,console}.axle`

**ABI / mangling** :
- `axle_common/src/abi.rs` (1168 LoC, `stdlib_symbol`, `runtime_symbol`, `symbol`, `fn_name`, `RUNTIME_FUNCTIONS`)
- `axle_common/src/limits.rs`, `lang.rs`
- `axle_hir/src/stdlib_metadata.rs` (`StdlibMetadata`, `HirClassExport`, `exception_class_name::*`)
- `axle_hir/src/ty.rs` (`mono_dimension`)

**Sema / codegen** :
- `axle_sema/src/hir_builder/stdlib_class/{mod,synthesize,register,native_fn,instantiate,free_function,type_ref}.rs`
- `axle_codegen/src/hir_codegen/alloc/{mod,heap,arena_inline,stack,shared,refcount,free}.rs`

**Docs et roadmap** :
- `.claude/docs/runtime/README.md`, `.claude/docs/stdlib/README.md`
- `.claude/docs/sema/lowering/stdlib-class-synthesis.md`
- `.claude/docs/memory/ownership/keywords.md`
- `.claude/roadmap/remaining.md` §3 (Native→Axle migration) et §11 (Stdlib redesign)
- `.claude/docs/sema/typing/bounds-analysis.md`

**Macros et build** :
- `axle_stdlib_macros/src/lib.rs` (`#[axle_native]`)
- `axle_stdlib/build.rs` et `build_modules/{native_scan,metadata}.rs`

### 0.2 État actuel quantifié

| Indicateur | Valeur |
|---|---|
| Fichiers `native/*.rs` (stdlib) | **45 fichiers** |
| LoC Rust natifs stdlib | **10 450 LoC** |
| Fonctions `#[axle_native]` stdlib | **630 exports** |
| Fichiers `axle/*.axle` (stdlib) | **34 fichiers** |
| LoC Axle stdlib | **1 886 LoC** |
| Fichiers `native/*.rs` (runtime) | **2 fichiers** (console, lang) |
| LoC Rust natifs runtime | **191 LoC** |
| LoC `axle_runtime/src/*.rs` (cœur) | **2 829 LoC** (arena 620, mutex 327, ffi 327, marshal 323, thread 271, refcount 224, exception 411, memory 277, lib 49) |
| LoC `axle_common::abi` | **1 168 LoC** |
| LoC `axle_hir::stdlib_metadata` | **621 LoC** |
| Sites `synthesize` sema (`stdlib_class/*`) | **952 LoC** |
| Top 5 fichiers natifs par LoC | `text/text.rs` (554), `system/process.rs` (522), `numeric/math.rs` (503), `time/datetime.rs` (414), `net/http.rs` (369) |

### 0.3 Diagnostic en une phrase

> La frontière "Axle = données et logique, Rust = OS" a dérivé : ~85 % du code Rust hors-runtime
> implémente de la logique métier (collections, parseurs, hash, checksums, regex, math, escape,
> datetime…) qui paie un coût FFI structurel sans rien apporter que le langage Axle ne pourrait
> exprimer une fois libc directement liable. Le runtime, lui, est **net** : ses 9 modules sont
> strictement OS / primitives bas niveau.

---

## §1 Audit détaillé

### 1.1 Inventaire des natifs (classification migrable / doit-rester-native)

Classification :
- **A** — Migrable trivialement, **aucune** feature langage manquante (algos purs sur primitifs ou string)
- **B** — Migrable, **gated sur 1 feature langage** (libc bindings, allocation dynamique Axle, ou `unsafe` block)
- **C** — Migrable, **gated sur ≥ 2 features** (collections génériques : libc + generics + hashCode trait)
- **D** — **Doit rester natif** (primitive runtime, syscall raw, atomique, ABI Rust irréductible)

#### Détail par groupe

**`native/core/*` (531 LoC, 4 fichiers)**

| Fichier | LoC | Classification | Justification |
|---|---|---|---|
| `core/bits.rs` | 159 | **A** | `count_ones`, `leading_zeros`, `swap_bytes`, `rotate_left/right`, `reverse_bits`. Tous mappables à des intrinsics LLVM exposés en Axle (cf. §2.3 — `@popcount`, `@ctlz`, `@bswap`). Aucune raison de payer FFI pour ces 14 fns. |
| `core/ascii.rs` | 144 | **A** | `isDigit`, `isAlpha`, `isWhitespace`, `toLower`, `toUpper`. Pures comparaisons `char` arithmétiques. **Triviale** : déjà exprimables en Axle aujourd'hui (cf. `axle/core/ascii.axle` qui en a 25 LoC). |
| `core/checks.rs` | 220 | **A** | Guards `requireNonNull`, `requirePositive`, `requireInRange`, `checkBounds`. Pure logique conditionnelle + throw. **Triviale**. |
| `core/util.rs` | 8 | **A** | Stub vide. Aucune valeur. |

**`native/numeric/*` (679 LoC, 3 fichiers)**

| Fichier | LoC | Classification | Justification |
|---|---|---|---|
| `numeric/math.rs` | 503 | **A pour 90 %, D pour `sin/cos/exp/log`** | Les fonctions transcendantes ont besoin de **libm** (`libm::sin`, etc.) qu'on expose **directement** côté Axle (cf. §2.4). Pas besoin d'un wrapper Rust qui ne fait que `x.sin()`. Les fonctions purement entières (`abs`, `min`, `max`, `popcount`) deviennent intrinsics. |
| `numeric/random.rs` | 176 | **A** | xoshiro256** est 100 % en logique entière. Le seeding initial via `Instant::now()` se résout en exposant `clock_gettime` libc directement. **Migration immédiate possible.** |

**`native/text/*` (3 462 LoC, 13 fichiers)** — le gros morceau

| Fichier | LoC | Classification | Justification |
|---|---|---|---|
| `text/text.rs` | 554 | **B** | `substring`, `trim`, `toLowerCase`, `indexOf`, `replace`, `split`. Aujourd'hui en pur Rust sur `&str` + `String::with_capacity`. Pour migrer en Axle, besoin de : (1) `StringBuilder` mutable (gated sur `Vec<u8>` Axle = collection dynamique), (2) iteration char-par-char sur UTF-8 (gated sur `unsafe` pointer arith pour `CStr::from_ptr` côté Axle, ou décodage UTF-8 implémenté en Axle). |
| `text/boxing.rs` | 259 | **B** | `Integer.parseInt`, `Long.parseLong`, `Double.parseDouble`. Algos pure (strtol, strtod). Migration directe une fois libc `strtol`/`strtod` exposé OU une fois `StringBuilder` Axle disponible. |
| `text/checksum.rs` | 110 | **A** | CRC32 + Adler-32. Pure logique entière sur `&[u8]`. Migrable **dès** que `string.as_bytes() -> i8[]` est exprimable côté Axle (ou via `__charAt(i) : i32` itéré). |
| `text/escape.rs` | 173 | **A/B** | HTML escape / unescape, SQL escape, shell escape. Pure construction de string. Gated uniquement sur `StringBuilder`. |
| `text/encoding.rs` | 271 | **B** | Base64, hex, URL-encode. Algos entiers sur bytes. Gated sur `StringBuilder`. |
| `text/csv.rs` | 193 | **B** | Parseur CSV ligne-par-ligne. Pure logique + alloc string. Gated sur `StringBuilder` + `ArrayList<string>`. |
| `text/json.rs` | 329 | **B** | Validateur récursif-descent. Algo + alloc string. Gated sur `StringBuilder`. |
| `text/url.rs` | 250 | **B** | Parseur URL (schéma, host, port, path, query). Algo string. Gated sur `StringBuilder`. |
| `text/uuid.rs` | 183 | **A** | RFC 4122 v4. xoshiro256** + format hex. Algo entier + StringBuilder. |
| `text/hashing.rs` | 100 | **A** | FNV-1a, djb2, hash_combine. Pures multiplications + xor. **Migration immédiate possible.** |
| `text/version.rs` | 293 | **B** | SemVer parser. Algo + alloc string. Gated sur `StringBuilder`. |
| `text/regex.rs` | 322 | **D** | Wrappe le crate `regex` (Rust). Re-implémenter un NFA en Axle est un projet à part — **garder natif** et l'exposer via FFI propre `__axle_regex_*`. |

**`native/collections/generic/*` (599 LoC, 3 fichiers + mod)**

| Fichier | LoC | Classification | Justification |
|---|---|---|---|
| `collections/generic/hashmap.rs` | 225 | **C** | Cartesian product 3×4 = 12 mono-T via `paste!`. Mux d'un `Mutex<HashMap<KS, VS, ahash::RandomState>>`. Migration **gated sur** : (1) `__heap_alloc(n)` Axle, (2) `unsafe` pointer arith pour buckets, (3) `hashCode` générique trait-like. **Cœur de cible** : la majeure partie du gain perf vient d'ici. |
| `collections/generic/arraylist.rs` | 213 | **C** | `Mutex<Vec<S>>` mono-T. Mêmes blockers + besoin de `Vec::push/grow/memcpy`. **Cœur de cible**. |
| `collections/generic/hashset.rs` | 161 | **C** | Mêmes blockers que HashMap. Dérivable de HashMap<K, ()> une fois HashMap migré. |

**`native/io/*` (1 318 LoC, 5 fichiers)**

| Fichier | LoC | Classification | Justification |
|---|---|---|---|
| `io/file.rs` | 182 | **B** | Wrap `std::fs::*`. Migration : exposer `open`, `close`, `read`, `write`, `stat`, `unlink` libc directement. |
| `io/buffered.rs` | 328 | **B** | `BufReader`/`BufWriter`. Implémentable en Axle pur dès qu'on a libc + `Vec<u8>`. |
| `io/path.rs` | 325 | **A/B** | Manipulation string de chemins (split par `/` ou `\`). Pure logique string ; gated sur `StringBuilder`. |
| `io/scanner.rs` | 168 | **B** | Lit stdin, parse i32/i64/f64. Composable depuis `BufferedReader` + `parseInt`. |
| `io/streams.rs` | 300 | **B** | `FileInputStream` etc. Wrappers libc `read`/`write`. |

**`native/concurrent/*` (999 LoC, 6 fichiers)**

| Fichier | LoC | Classification | Justification |
|---|---|---|---|
| `concurrent/atomics.rs` | 191 | **D** | `AtomicI32::fetch_add` etc. **Doit rester natif** — atomiques sont des intrinsics matérielles, exposables via `@llvm.atomic.*` en Axle mais cet effort en vaut pas la peine vu la taille minuscule du wrapper. Alternative : on déclare `native fn` mappées directement sur `__atomic_fetch_add_4` libc/gcc. |
| `concurrent/locks.rs` | 231 | **D** | `parking_lot::Mutex`, `RawRwLock`. **Doit rester natif** — futex Linux + SRWLOCK Windows. Logique de plate-forme irréductible. |
| `concurrent/threads.rs` | 259 | **D** | `std::thread::spawn` + `JoinHandle`. Le `Thread.start(Runnable)` est aujourd'hui un stub `UnsupportedOperationException` — gated sur closures. **Garder natif** ; la migration consiste à **réduire** ce fichier au minimum (spawn/await/threadId/sleep). |
| `concurrent/channels.rs` | 202 | **D** | `crossbeam_channel`. Implémentation lock-free non-trivial. **Garder natif** ou réécrire en Axle quand atomics + alloc Axle disponibles (Phase 4+). |
| `concurrent/latch.rs` | 116 | **D** | `Mutex` + `Condvar`. **Garder natif**. |

**`native/system/*` (1 287 LoC, 7 fichiers)**

| Fichier | LoC | Classification | Justification |
|---|---|---|---|
| `system/process.rs` | 522 | **B** | Argv (cache `OnceLock<Vec<String>>`), cwd (`std::env::current_dir`), env vars. Migrable : libc `argv`, `getcwd`, `getenv`, `setenv`. |
| `system/env.rs` | 134 | **B** | `getEnv`, `setEnv`, `unsetEnv`, listEnv. Libc directe. |
| `system/system.rs` | 311 | **B** | `osName`, `osArch`, `nanoTime`, `availableProcessors`. Mix `cfg!` + libc `sysconf`. **Reste partiellement natif** pour la partie `cfg!` (sauf si `#[cfg(unix)]` Axle existe — voir blocker §4.5). |
| `system/process.rs` (Process spawning) | inclus | **D** | Spawn d'un sous-process : `posix_spawn` ou `CreateProcess`. Trop variable cross-plat — garder un fin wrapper Rust. |
| `system/log.rs` | 110 | **A** | Wrap `eprintln!` avec niveaux. Pure construction de string + write stderr. |
| `system/cli.rs` | 108 | **A** | Parser argv. Pure logique. |
| `system/sysinfo.rs` | ~100 | **B** | RAM, CPU. Libc `sysconf(_SC_NPROCESSORS_ONLN)`, `getrusage`. |

**`native/net/*` (982 LoC, 5 fichiers)**

| Fichier | LoC | Classification | Justification |
|---|---|---|---|
| `net/socket.rs` | 329 | **B** | `std::net::TcpStream`. Migrable une fois `socket`/`connect`/`bind`/`accept`/`recv`/`send` libc exposés. |
| `net/http.rs` | 369 | **B** | Parser HTTP rudimentaire + builder. Migrable dès `Socket` Axle + `StringBuilder`. |
| `net/dns.rs` | 124 | **D ou B** | `std::net::ToSocketAddrs` → `getaddrinfo`. Libc directe une fois `getaddrinfo` exposé. Mais struct C complexe — peut rester natif fin wrapper. |
| `net/inet.rs` | ~80 | **A** | Parse `1.2.3.4` → `u32`. Logique pure. |
| `net/timeout.rs` | ~80 | **B** | setsockopt. Libc directe. |

**`native/time/*` (~600 LoC, 2 fichiers)**

| Fichier | LoC | Classification | Justification |
|---|---|---|---|
| `time/time.rs` | ~180 | **B** | `nanoTime`, `currentMillis`. Libc `clock_gettime`. |
| `time/datetime.rs` | 414 | **A** | Howard Hinnant `civil_from_days` / `days_from_civil`. **Algorithme entier pur** — migration immédiate possible une fois divisions Euclidienne + format string disponibles. |

**Infrastructure (`handles.rs`, `errors.rs`, `lang/mod.rs`, runtime natives)**

| Fichier | LoC | Classification | Notes |
|---|---|---|---|
| `native/handles.rs` | 343 | **D** | Cœur de la gestion handle `i64` → `Box<T>`. **Doit rester natif** mais sa surface se réduit drastiquement à mesure que les collections migrent. À terme : ne gère plus que les classes vraiment-natives (Mutex, RWLock, Channel, regex Pattern, raw socket fd, raw file fd). |
| `native/errors.rs` | 50 | **D** | `AxleError`, `AxleResult`, `msg::*` constants. |
| `axle_runtime/native/console.rs` | 146 | **D** | stdio. |
| `axle_runtime/native/lang.rs` | 45 | **D** | Object/Throwable stubs. |

#### Synthèse classification

| Classe | LoC | % du natif | Décision |
|---|---|---|---|
| **A** (migration immédiate) | ~2 250 LoC | 22 % | Migrer en Phase 1 (étapes 1-3 §5) |
| **B** (gated 1 feature) | ~4 800 LoC | 47 % | Migrer en Phase 2-3, après libc exposé et `StringBuilder` |
| **C** (gated ≥ 2 features) | ~600 LoC | 6 % | Migrer en Phase 4 (HashMap/Vec génériques) |
| **D** (reste natif) | ~2 800 LoC | 25 % | Garde-fou — voir §6 |

**Résultat cible** : passer de **10 450 LoC Rust natif stdlib** à **~2 800 LoC Rust natif**, avec
~7 650 LoC déplacés vers `axle_stdlib/axle/`.

### 1.2 Coût FFI mesuré par opération

Pour comprendre le gain visé, prenons trois opérations canoniques.

#### `HashMap.put(K, V)` (hot path)

**Aujourd'hui** (`__axle_stdlib_collections_HashMap_string_i64_put`) :

```
[Axle codegen]                          [Rust FFI]
1. lit handle (i64) du champ this       (1 instr LLVM)
2. matérialise AxleString k (malloc+memcpy via from_rust ?
   → en réalité k est déjà AxleString, copié direct comme i8*) (0)
3. call __axle_stdlib_collections_HashMap_string_i64_put
                                        4. with_locked → branche sur threads_spawned
                                           - mono-thread : get_mut sans verrou (∼6 instr)
                                           - multi-thread : Mutex::lock (atomic CAS + futex possible)
                                        5. k_to_store : AxleString → String
                                           ⇒ str_to_string → CStr::from_ptr (strlen) → to_string (malloc + memcpy)
                                        6. HashMap::insert :
                                           - hash de la string (ahash, ~10 ns)
                                           - probing linéaire si rehash nécessaire
                                           - clone du String dans la table
                                        7. return ()
```

**Coût total estimé** par `put` (mono-thread, sans rehash) :
- 1 call FFI (~5-10 cycles overhead Inkwell)
- 1 strlen() sur la clé (linear sur la string)
- 1 malloc + 1 memcpy pour cloner la clé string-side
- 1 hash ahash (10-15 ns)
- 1 store dans la table

**Instructions LLVM générées au call site** : 1 call + load handle + bool extension de l'arg = ~5 instr.

**Cible Axle pur** (cf. §3.2) :
- 0 call FFI (inline du `put` complet ou call à une fn Axle monomorphisée qui s'inline aussi)
- 1 hash (FNV-1a 64 sur les bytes — on a déjà `fnv1aBytes` à 5 lignes)
- 1 probe bucket
- 1 store (memcpy direct, pas de marshal)

**Gain estimé** : suppression du strlen + malloc + memcpy de cloning, qui dominent pour des clés
courtes. Sur des clés de 16 octets, on passe d'env. ~120 cycles à ~40 cycles. **3× sur le hot path
de `put` court**.

#### `ArrayList.get(i)` (hot path)

**Aujourd'hui** : 1 call FFI + 1 bounds check + 1 clone (pour les `string`, c'est un `to_string()`
qui malloc+memcpy). **Pour `ArrayList<i32>`** : 1 call FFI + 1 bounds check + 1 deref.

**Instructions LLVM au call site** : 1 call (full ABI), pas d'inlining (Rust est dans une autre
unité de compilation). LLVM voit `i32 __axle_stdlib_collections_ArrayList_i32_get(i64, i32, ptr)`
et n'a aucune visibilité sur le corps.

**Cible Axle pur** : `arr[i]` après bounds check = 2 instr LLVM (GEP + load). LLVM peut hoist le
bounds check hors d'une boucle si l'analyse de bornes le permet.

**Gain LLVM** : ~50 cycles → ~3 cycles par `get` dans une boucle chaude. **C'est l'écart le plus
violent du fichier.**

#### `string.substring(s, a, b)`

**Aujourd'hui** :
- 1 call FFI
- 1 strlen() (depuis AxleString)
- 1 walk char_indices() pour trouver byte offsets (UTF-8 aware)
- 1 malloc + memcpy de la slice
- 1 return AxleString (le malloc reste alloué, transféré au runtime)

**Cible Axle pur** : la string Axle est déjà `(ptr, len)` (pas null-term — voir §2.5 qui propose
une nouvelle ABI string `{ptr, len}` plutôt que C-string). Substring = 1 alloc + 1 memcpy. Plus de
char_indices si on accepte de travailler en **byte indices** (cf. décision §4.7).

**Gain** : suppression du strlen() (O(n) sur des strings longues). Suppression de la traversée
char_indices ou décision de la garder pour la justesse UTF-8.

### 1.3 Blockers sema/codegen identifiés (liste exhaustive)

Numéroté pour référence dans §4.

1. **Allocation dynamique Axle-side** : Aujourd'hui `i32[N]` accepte un `N` constant, mais
   `i32[n]` où `n` est runtime tombe sur un chemin codegen qui passe `malloc(n * 4)`. On a déjà
   `mem/malloc_array.rs` qui implémente ça. **Statut** : présent partiellement, manque l'exposition
   d'une primitive Axle `__heap_alloc(bytes: i64) -> ptr` callable depuis `.axle`.

2. **Pointer arithmetic / raw pointer types côté Axle** : aujourd'hui le langage n'a pas
   `*mut i8`. Sema rejette toute syntaxe pointeur. La migration de HashMap nécessite de pouvoir
   stocker un `*mut Bucket` dans un champ. **Statut** : zéro support, blocker majeur.

3. **`unsafe { ... }` block** : doit pouvoir sauter les bounds checks et accepter des ops mémoires
   non vérifiables (déréf raw pointer, cast pointeur). **Statut** : zéro, mentionné comme TODO
   roadmap §3.2.

4. **Generics bounds (`T: Hashable`, `T: Eq`)** : la sema actuelle a un système monomorphisation
   par mono-dimension (i32/i64/f64/string — 4 dims). Mais il n'y a **aucun** mécanisme de bound :
   un `T` quelconque ne peut pas garantir l'existence d'une méthode `hashCode(self)`. **Statut** :
   absent. Sans ça, on ne peut pas écrire `HashMap<K, V>` générique au-delà des 4 mono-dims.

5. **Trait dispatch (table de méthodes pour `interface`)** : `interface Hashable { hashCode() : i64; }`
   existe en syntaxe (`axle/lang/`), mais le dispatch dynamique sur `interface` n'est pas câblé
   (cf. roadmap §11.2 "gated on interface dispatch"). **Statut** : interfaces déclarables mais
   non-dispatchables.

6. **Operator overloading / methods sur primitives** : `i32 + i32` est OK ; mais `string + i32`
   passe par `__string_concat` mangling au codegen. Migration de StringBuilder demande pouvoir
   définir `(self : StringBuilder).+(other : string) : StringBuilder` ou équivalent. **Statut** :
   pas de surcharge utilisateur — codegen a une table figée.

7. **Const generics (`HashMap<K, V, INITIAL_CAP: i32 = 16>`)** : pas requis pour MVP — on peut
   passer la cap en arg de ctor. Marqué pour mémoire.

8. **`native fn` direct vers symbole libc (sans wrapper Rust)** : aujourd'hui `native fn pi() : f64;`
   doit avoir un `#[axle_native] fn __axle_stdlib_math_pi()` en Rust. Pour exposer `malloc`,
   `read`, `write` etc. directement, il faut un **modificateur** `native fn` qui dit "le symbole
   est tel quel, ne mangle pas, ne cherche pas de Rust" (cf. §2.4). **Statut** : zéro support
   aujourd'hui, mais facile (juste un attribut + bypass du mangler).

9. **`cfg(unix)` / `cfg(windows)` côté Axle** : pour la couche libc, certains symbols ne sont
   POSIX (`fork`, `pipe`), d'autres Win32 (`CreateFile`). Sans conditionnel, il faut un wrapper
   Rust qui choisit. Roadmap §3.2 mentionne. **Statut** : zéro.

10. **`hashCode` synthétisé par mono-dim côté codegen** : alternative à 4 (generic bound). Le
    codegen synthétise lui-même la bonne implémentation hash selon la mono-dimension du `T` au
    site d'instantiation. Plus simple que les bounds. **Statut** : à concevoir.

11. **String mutables (`StringBuilder`)** : la string Axle est `i8*` C-string immutable. Pour
    construire des strings, il faut un type mutable. Migration : `class StringBuilder { ... }`
    en Axle pur dès qu'on a `Vec<u8>` ou `i8[n]` dynamique.

12. **Bytes/octets de string (`s.bytes()` ou `s.as_bytes() : i8[]`)** : pas d'API actuelle pour
    itérer les bytes d'une string depuis Axle. Bloque tout parseur (CSV, JSON, URL, etc.).

13. **Fold cross-module FFI declarations** : si on déclare `native fn malloc(n: i64) : ptr;`
    dans `std/ffi/libc/mem.axle` et qu'il est utilisé dans `std/collections/vec.axle`, sema
    doit pouvoir résoudre l'import sans le wrapper Rust. **Statut** : actuel pipeline va chercher
    le symbole côté Rust via `axle_stdlib::native::*` — il faut ajouter un chemin "déclaration
    pure".

### 1.4 Bugs/UB latents dans le code natif actuel

J'ai identifié les points suivants en lisant `handles.rs`, `marshal.rs`, et `arena.rs` :

#### B1 — `handles::with` ne vérifie pas le type (déjà documenté)

Dans `handles.rs:62-72` :
```rust
pub fn with<T: 'static, R>(handle: i64, f: impl FnOnce(&T) -> R) -> Option<R>
```

Le typage est confié au codegen ("the Axle type system guarantees a `HashMap` handle is only
ever passed to `HashMap` methods"). Mais :
- Un bug compilateur ⇒ UB silencieux.
- Un `release::<HashMap<i32, i32>>(h)` puis `with::<HashMap<i32, i32>>(h)` ⇒ use-after-free UB.

**Sévérité** : confirmé dans roadmap §4.1 ("type / generation tagging on handles" = P1 mais pas
fait). À mitiger pendant la migration ou avant.

#### B2 — `with_mut` lock elision potentiellement subtile

`handles.rs:218-242` :
```rust
pub fn with_mut<T: 'static, R>(handle: i64, f: impl FnOnce(&mut T) -> R) -> Option<R> {
    if axle_runtime::thread::threads_spawned() {
        let m = unsafe { &*(handle as *const parking_lot::Mutex<T>) };
        Some(f(&mut m.lock()))
    } else {
        let m = unsafe { &mut *(handle as *mut parking_lot::Mutex<T>) };
        Some(f(m.get_mut()))   // pas de lock
    }
}
```

Race possible : entre la lecture de `threads_spawned()` et la construction de `&mut *(handle as
*mut Mutex<T>)`, un autre thread peut être spawné (`spawn` flip le flag *avant* de lancer le
thread, donc le nouvel thread voit `true`). Le **thread courant** qui a lu `false` continue dans
la branche sans verrou — mais à ce point, le nouveau thread ne tourne pas encore (il n'est lancé
qu'après le store du flag). **Donc le contrat est sauf**, mais subtile. La doc actuelle l'explique
bien.

**Risque résiduel** : si un futur callsite **stocke** le résultat de `threads_spawned()` plus tôt
et fait des trucs entre, on pourrait avoir une fenêtre. Documenter explicitement.

#### B3 — `AxleString::from_rust` malloc sans matching free du runtime

`marshal.rs:75-100` :
```rust
let raw = libc::malloc(bytes.len()) as *mut c_char;
// ...
Self { ptr: raw }
```

Le commentaire dit "ownership transfers to the Axle runtime, which frees via `libc::free`". OK,
mais **où** le runtime libère ces strings ? Rien en arena_free_all, refcount, ou exception_drop.

J'ai cherché : aucune fonction côté `axle_runtime/src/*` ne touche un retour `AxleString`. Donc
**chaque appel FFI qui retourne une AxleString fuit la mémoire**.

C'est un **leak structurel** observable même sur un appel simple `let s = File.readAll()`.

**Sévérité** : leak permanent, croît avec l'usage. Critique.

Confirmé indirectement par la roadmap §4.4 ("Exception placeholder size") qui parle de leaks
mais pas spécifiquement de strings.

**Recommandation** : la migration vers Axle pur StringBuilder résout ça mécaniquement (les
strings deviennent arena ou heap-owned avec free déterministe).

#### B4 — `axle_native_throw` peut être appelé alors qu'une exception est déjà en cours

Dans `exception.rs` (extrait, non recopié), `axle_native_throw` écrit dans le slot thread-local
sans tester. Si un destructor de `Box::from_raw` panique pendant `release::<T>` et essaye de
throw, on écrase la précédente. **Bénin** mais imprévisible.

#### B5 — `ArrayList<f64>.indexOf(NaN)` retourne -1, jamais 0

`arraylist.rs` : `l.iter().position(|x| *x == needle)` — `NaN != NaN`. C'est documenté ("f64's
PartialEq says NaN != NaN…") mais c'est piégeux.

#### B6 — `HashMap_i32_i32_get` : double lookup si get suivi de containsKey

API documentée comme "get throws, containsKey first if absence is expected". Mais 2 lookups
hashmap. Code Axle idiomatique :
```axle
if (map.containsKey(k)) { let v = map.get(k); ... }
```
= 2× hash + 2× probe. La cible Axle pur peut exposer `Optional<V>` via `T?` (nullable wrapper)
sans throw.

#### B7 — `process.argAt` SIGSEGV (déjà ouvert dans roadmap §2)

Confirmé.

#### B8 — `Pattern.new` n'a pas de `close()` automatique

Le `Regex` reste alloué jusqu'à `release`. Si une fonction crée un Pattern dans une boucle, leak.
Roadmap §4.1 "handles cycle of life".

#### B9 — `chained AxleString::from_rust` dans tight loop

Toutes les ops string (replace, trim, etc.) allouent une nouvelle `AxleString` à chaque appel,
qui n'est jamais libérée (cf. B3). Une boucle `for (i in 0..1000) s = s.trim();` leak 1000 strings.

### 1.5 Violations de responsabilité

#### V1 — Logique métier dans le runtime ? **NON, runtime propre**.

J'ai checked `axle_runtime/src/` :
- `arena` : allocation
- `refcount` : Arc-like
- `mutex` : sync primitives
- `thread` : spawn/await/raw_alloc
- `exception` : throw bridge
- `marshal` : ABI primitives (AxleString, AxleException ZST)
- `ffi` : printf, conversions string, exports
- `memory` : huge pages

**Aucune logique métier**. Le runtime est conforme.

#### V2 — Logique syscall dans la stdlib

Beaucoup. Quasiment tous les `native/io/*.rs`, `native/net/*.rs`, `native/system/*.rs` font des
appels `std::fs::*`, `std::net::*`, `std::env::*` mélangés avec de la logique (caching argv,
formatage chemins, etc.). C'est la cible naturelle de la phase migration : extraire les syscalls
purs dans un **`axle_runtime::syscall::*`** (cf. roadmap §3.4), et laisser la logique tomber côté
Axle.

#### V3 — Logique d'allocateur dans la stdlib

`handles::register::<T>(value)` fait `Box::into_raw(Box::new(value))` — ça **n'utilise pas**
`axle_arena_allocate` ni `axle_shared_alloc`. Une `HashMap` allouée par `__axle_stdlib_collections_HashMap_string_i64_new()`
n'est **invisible** au système d'ownership Axle (escape analysis, arena reset, etc.). C'est la
violation conceptuelle centrale qui motive la migration.

#### V4 — Cycle de dépendance `axle_stdlib → axle_hir`

`axle_stdlib/native/handles.rs` importe `axle_hir::stdlib_metadata::exception_class_name`. Inverse
des couches : runtime devrait pas dépendre de HIR. C'est cosmétique (juste des `&'static str`),
mais à cleaner.

#### V5 — `axle_runtime` réexporte `axle_native_lang` + `axle_native_console`

`axle_runtime/src/lib.rs:24-32` :
```rust
#[path = "../native/lang.rs"] pub mod axle_native_lang;
#[path = "../native/console.rs"] pub mod axle_native_console;
```

Ce sont des `#[axle_native]` (logique métier *minimaliste* — stdio + Object stubs). Architecturalement,
ça brouille la ligne "runtime = OS, pas logique". L'argument actuel : "stdio est partie de l'OS
interface". Acceptable mais à documenter.

### 1.6 Synthèse priorisée

| Prio | Item | Effort | Bénéfice |
|---|---|---|---|
| **P0** | Exposer libc directement (malloc/free/memcpy/strlen/read/write/open/close) | M | Débloque toute la suite |
| **P0** | Définir l'ABI string moderne `{ptr, len, cap}` Axle-natif | M | Sans ça, StringBuilder impossible |
| **P0** | Plan résolution string-leak (B3, B9) | L | Bloque la mise en prod |
| **P1** | Spec `unsafe` block + raw pointer types | L | Bloque collections + StringBuilder |
| **P1** | `__heap_alloc(bytes)` callable depuis Axle | S | Triviale, bloque tout |
| **P1** | `hashCode` synthétisé par codegen (blocker #10) | M | Évite trait bounds |
| **P2** | Migrer A-grade (core/bits, ascii, checks, hashing, checksum) | S | Quick wins, valide le pipeline |
| **P2** | Type+gen tagging sur handles (B1) | M | Sécurité mémoire |
| **P3** | Migrer B-grade (text/escape, text/uuid, datetime, …) | M | Réduit grande partie du natif |
| **P4** | Migrer C-grade (HashMap/Vec/HashSet génériques) | L | Le gros morceau perf |
| **P4** | Mettre runtime en mode "réduit au strict OS" | M | Cleanup |

---

## §2 Architecture cible

### 2.1 Arborescence stdlib réorganisée

```
crates/axle_stdlib/
├── axle/
│   ├── prelude.toml
│   │
│   ├── ffi/                              ← NOUVEAU
│   │   ├── libc/                         ← couche libc directe, pas de wrapper Rust
│   │   │   ├── mem.axle                  malloc/free/calloc/realloc/memcpy/memset/memmove
│   │   │   ├── string.axle               strlen/strcmp/strncmp/strcpy (raw, sans utf8)
│   │   │   ├── fs.axle                   open/close/read/write/lseek/stat/unlink/mkdir
│   │   │   ├── proc.axle                 getpid/getppid/getcwd/chdir/getenv/setenv
│   │   │   ├── socket.axle               socket/bind/listen/accept/connect/recv/send/getaddrinfo
│   │   │   ├── time.axle                 clock_gettime/nanosleep/gettimeofday
│   │   │   ├── math.axle                 libm: sin/cos/exp/log/pow/sqrt/atan2 (intrinsics LLVM préférés quand possible)
│   │   │   ├── stdio.axle                printf/fprintf/fputs/fgets (gardés pour debug — Console.print reste prioritaire)
│   │   │   └── constants.axle            EINVAL/ENOENT/O_RDONLY/AF_INET/etc. par cfg(unix|windows)
│   │   ├── win32/                        ← stubs cfg(windows)
│   │   │   ├── kernel32.axle             CreateFile/ReadFile/WriteFile/CloseHandle
│   │   │   └── ws2_32.axle               WSAStartup/WSASocket/...
│   │   └── llvm/                         ← intrinsics LLVM (popcount, ctlz, bswap, atomics)
│   │       ├── bits.axle                 @llvm.ctpop.i32, @llvm.ctlz.i64, @llvm.bswap.i64, etc.
│   │       └── atomic.axle               @llvm.atomic.load, @llvm.atomic.cmpxchg
│   │
│   ├── primitive/                        ← NOUVEAU
│   │   ├── ptr.axle                      type Ptr<T> (opaque tag + alignment)
│   │   ├── slice.axle                    type Slice<T> = { ptr: Ptr<T>, len: i64 }
│   │   ├── string_view.axle              type StringView = { ptr: Ptr<i8>, len: i64 } (borrow)
│   │   └── constants.axle                MEM_PAGE_SIZE, MAX_HEAP_OBJECT, ARENA_ALIGN
│   │
│   ├── collections/                      ← réorg majeure
│   │   ├── vec/
│   │   │   ├── vec.axle                  Vec<T> impl (header + body)
│   │   │   ├── grow.axle                 strategy croissance (doubling)
│   │   │   └── constants.axle            INITIAL_CAP=8, GROWTH=2, LOAD_FACTOR_NONE
│   │   ├── hash_map/
│   │   │   ├── hash_map.axle             HashMap<K,V> Robin-Hood probing
│   │   │   ├── probing.axle              helpers probe_distance, find_slot
│   │   │   ├── rehash.axle               double + remap
│   │   │   └── constants.axle            INITIAL_CAP=16, LOAD_FACTOR=0.875, TOMBSTONE=u64::MAX
│   │   ├── hash_set/
│   │   │   └── hash_set.axle             alias HashMap<T, ()>
│   │   ├── string_builder/
│   │   │   ├── string_builder.axle       StringBuilder (Vec<i8> underlying)
│   │   │   └── format.axle               formatI32/formatI64/formatF64 (utilisent libc snprintf en interne)
│   │   ├── btree_map/                    futur (Phase 5+)
│   │   ├── linked_list/                  futur (Phase 5+)
│   │   ├── deque/                        futur
│   │   ├── bit_set/                      futur
│   │   └── hashing/
│   │       ├── hashers.axle              FNV-1a, wyhash (mode déterministe par cfg debug)
│   │       └── traits.axle               (post-feature trait dispatch) HashFn<T>
│   │
│   ├── core/                             ← inchangé (déjà partiellement en Axle)
│   │   ├── ascii.axle                    + bits.axle + checks.axle + util.axle
│   │   └── ...
│   │
│   ├── numeric/
│   │   ├── math.axle                     délégation à ffi/libc/math.axle (+ intrinsics LLVM)
│   │   └── random.axle                   xoshiro256** en Axle pur
│   │
│   ├── text/
│   │   ├── string_ops.axle               substring/trim/replace/split/indexOf (Axle pur sur StringView)
│   │   ├── escape.axle                   html/sql/shell escape (Axle pur)
│   │   ├── hashing.axle                  fnv1a/djb2 (Axle pur)
│   │   ├── checksum.axle                 crc32/adler32 (Axle pur)
│   │   ├── boxing.axle                   parseInt/parseLong via libc strtol
│   │   ├── encoding.axle                 base64/hex/url-encode (Axle pur)
│   │   ├── uuid.axle                     RFC 4122 v4 (Axle pur)
│   │   ├── version.axle                  SemVer (Axle pur)
│   │   ├── csv.axle                      parseur CSV (Axle pur)
│   │   ├── json.axle                     validateur JSON (Axle pur)
│   │   ├── url.axle                      parseur URL (Axle pur)
│   │   ├── regex.axle                    GARDÉ NATIF (wrap regex crate)
│   │   └── constants.axle
│   │
│   ├── io/
│   │   ├── file.axle                     File class — délègue à ffi/libc/fs
│   │   ├── buffered.axle                 BufferedReader/Writer (Axle pur sur Vec<i8> + libc read/write)
│   │   ├── path.axle                     manipulation chemins (Axle pur)
│   │   ├── streams.axle                  FileInputStream/OutputStream (délègue libc)
│   │   └── scanner.axle                  composé de BufferedReader + parseInt
│   │
│   ├── net/
│   │   ├── socket.axle                   wrap ffi/libc/socket
│   │   ├── http.axle                     parseur HTTP en Axle pur
│   │   ├── inet.axle                     parse IPv4 (Axle pur)
│   │   └── dns.axle                      wrap getaddrinfo
│   │
│   ├── system/
│   │   ├── system.axle                   osName via cfg, nanoTime via libc clock_gettime
│   │   ├── process.axle                  cwd/chdir/env via libc (avec cache argv en Axle)
│   │   ├── env.axle                      getEnv/setEnv via libc
│   │   ├── sysinfo.axle                  via libc sysconf
│   │   ├── cli.axle                      pure Axle
│   │   └── log.axle                      pure Axle (write stderr)
│   │
│   ├── time/
│   │   ├── time.axle                     via libc clock_gettime
│   │   └── datetime.axle                 Howard Hinnant en Axle pur
│   │
│   ├── concurrent/                       ← MINIMISÉ (la majeure partie reste native)
│   │   ├── concurrent.axle               (déclarations des classes Thread/Lock/etc.)
│   │   └── atomic.axle                   wrap llvm/atomic (Axle pur si possible, sinon natif)
│   │
│   └── lang/
│       └── lang.axle                     (Exception cascade — inchangé)
│
└── native/                               ← FORTEMENT RÉDUIT
    ├── mod.rs
    ├── handles.rs                        (gestion handles — réduite à ~150 LoC)
    ├── errors.rs                         (unchanged)
    └── concurrent/                       (seul groupe restant majoritairement natif)
        ├── atomics.rs                    OU à terme migré aussi
        ├── locks.rs                      (futex/SRWLOCK irréductible)
        ├── threads.rs                    (spawn/join irréductible)
        ├── channels.rs                   (crossbeam wrap)
        └── latch.rs                      (Mutex+Condvar)
    └── text/
        └── regex.rs                      (wrap regex crate)
    # Tout le reste DISPARAIT
```

**Garde-fous tailles** : aucun fichier `.axle` > 350 LoC (P3). Les fichiers `constants.axle`
par dossier centralisent les magic numbers.

### 2.2 Schéma ASCII — flux d'appel (avant/après)

#### Avant (état actuel)

```
┌─────────────────────────────────────────────────────────────┐
│ user.axle:                                                  │
│   let m = new HashMap<string, i64>()                        │
│   m.put("foo", 42)                                          │
└─────────────────────────────────────────────────────────────┘
                            │
                            ▼  (codegen via stdlib_handle_new + mangling)
┌─────────────────────────────────────────────────────────────┐
│ LLVM IR:                                                    │
│   %h = call i64 @__axle_stdlib_collections_HashMap_string_i64_new()
│   %k = bitcast i8* @str_foo to i8*                          │
│   call void @__axle_stdlib_collections_HashMap_string_i64_put(│
│              i64 %h, i8* %k, i64 42)                        │
└─────────────────────────────────────────────────────────────┘
                            │
                            ▼  (FFI boundary — opaque)
┌─────────────────────────────────────────────────────────────┐
│ axle_stdlib/native/collections/generic/hashmap.rs:          │
│   handles::with_locked::<HMapInner_string_i64, ()>(h, (),   │
│     |m| { let key = AxleString → String; m.insert(key, v) })│
│                                                             │
│   → strlen(k)            ← libc                             │
│   → malloc(strlen+1)     ← libc                             │
│   → memcpy               ← libc                             │
│   → ahash::hash()        ← Rust crate                       │
│   → std::HashMap::insert ← Rust std (linear probing)        │
│   → maybe rehash → malloc more buckets                      │
└─────────────────────────────────────────────────────────────┘
                            │
                            ▼
┌─────────────────────────────────────────────────────────────┐
│ libc / kernel                                                │
└─────────────────────────────────────────────────────────────┘

Coût par .put :
- 1 FFI call (5-10 cycles overhead)
- 1 strlen O(n)
- 1 malloc + 1 memcpy
- 1 hash
- 1 store
- Pas d'inlining cross-language (LLVM ne voit pas le corps)
- Pas de specialization par site
```

#### Après (cible)

```
┌─────────────────────────────────────────────────────────────┐
│ user.axle:                                                  │
│   let m = new HashMap<string, i64>()                        │
│   m.put("foo", 42)                                          │
└─────────────────────────────────────────────────────────────┘
                            │
                            ▼  (codegen monomorphisé)
┌─────────────────────────────────────────────────────────────┐
│ LLVM IR (après monomorphisation HashMap<string, i64>):      │
│                                                             │
│   ; appel à la fonction Axle compilée + monomorphisée       │
│   call void @std_collections_hash_map_HashMap_string_i64_put(│
│              ptr %m_ptr, ptr %k_ptr, i64 %k_len, i64 42)    │
│                                                             │
│   ; ↑ cette fonction est compilée DEPUIS axle/collections/hash_map/hash_map.axle│
│   ; LLVM voit son corps, peut inliner, spécialiser, hoister │
└─────────────────────────────────────────────────────────────┘
                            │
                            ▼  (LLVM inline + specialization possibles)
┌─────────────────────────────────────────────────────────────┐
│ axle_stdlib/axle/collections/hash_map/hash_map.axle:        │
│   fn HashMap_string_i64.put(self, k, v) {                   │
│     hash = fnv1aBytes(k.ptr, k.len)        ← Axle pur       │
│     idx = hash & (cap - 1)                                  │
│     // probing en Axle pur, LLVM vectorise éventuellement   │
│     ...                                                     │
│   }                                                         │
└─────────────────────────────────────────────────────────────┘
                            │
                            ▼  (sur miss: libc malloc direct)
┌─────────────────────────────────────────────────────────────┐
│ ffi/libc/mem.axle:                                          │
│   native fn malloc(bytes : i64) : ptr; link_name="malloc"   │
│                                                             │
│   → libc malloc                                             │
└─────────────────────────────────────────────────────────────┘

Coût par .put :
- 0 FFI call si put est inliné par LLVM (le put compilé Axle est dans la même unité de compilation)
- 1 hash (FNV ou wyhash — Axle pur)
- 1 store
- Spécialization possible : si LLVM voit que la clé fait toujours 16 bytes, il inline tout
- inlining cross-call par LLVM (un .put dans une boucle peut fusionner)
```

### 2.3 Schéma ASCII — layout mémoire `HashMap<K, V>` en Axle

```
Layout (proposition Robin-Hood, open addressing, power-of-2 cap) :

class HashMap<K, V> {
    buckets:   ptr<Bucket<K, V>>,   // raw pointer Axle (gated #2)
    cap:       i64,                  // toujours puissance de 2, init 16
    len:       i64,                  // nombre d'éléments occupés
    tombstones: i64,                 // pour décider du shrink/rehash
}

struct Bucket<K, V> {
    state:     i8,        // 0=empty, 1=occupied, 2=tombstone
    psl:       i8,        // probe sequence length (Robin-Hood)
    _pad:      i16,       // align
    hash:      i32,       // cached hash (réduit comparaisons K==K coûteuses)
    key:       K,         // monomorphisé : i32 / i64 / f64 / StringView
    value:     V,         // monomorphisé pareil
}

Mémoire physique (cap=16, on suppose K=StringView 16o + V=i64 8o → bucket = 32o+padding) :

  buckets ─────►┌──────────┬──────────┬──────────┬──────────┐
                │ Bucket 0 │ Bucket 1 │ Bucket 2 │ ...      │
                │ state=0  │ state=1  │ state=2  │          │  (empty/occ/tombstone)
                │ psl=0    │ psl=2    │ psl=0    │          │
                │ hash=...  │ hash=... │ hash=... │          │
                │ key      │ key      │          │          │
                │ value    │ value    │          │          │
                └──────────┴──────────┴──────────┴──────────┘

Insertion m.put("foo", 42) :
  1. hash = fnv1aBytes("foo")             ← Axle pur
  2. idx = hash & (cap - 1) = hash mod cap
  3. probe bucket[idx] :
       si state==0 (empty)  → install (state=1, hash, key copié, value)
       si state==2 (tomb.)  → install ici (réutilise tombstone)
       si state==1 (occup.) :
           si bucket.hash == hash && bucket.key == "foo"  → update value
           sinon → Robin-Hood swap :
                    si current_psl > bucket.psl : on vole le slot, on continue avec l'ancien
                    sinon : on continue idx = (idx+1) & (cap-1), psl++
  4. après install : len++, vérifier (len * 8) > (cap * 7)  → rehash double

Rehash (len/cap > 0.875) :
  1. new_buckets = malloc(2 * cap * sizeof(Bucket))   ← libc direct
  2. memset(new_buckets, 0, ...)                       ← libc direct
  3. for each occupied bucket b in old : reinsert b dans new
  4. free(old buckets)                                  ← libc direct
  5. self.buckets = new_buckets, self.cap *= 2

Hash function :
  FNV-1a 64-bit. Déterministe (pas de seed random) en mode test ;
  en production peut prendre un seed initialisé à clock_gettime().
  Choix justifié : ahash dépend du crate, FNV est 30 LoC en Axle, perf comparable
  pour clés courtes (<32 bytes) qui dominent l'usage.
```

### 2.4 Comment libc est exposé : `native fn` direct

#### Concept

On introduit **une seule** extension syntaxique optionnelle : un attribut `@link_name` sur `native fn`.

```axle
// axle/ffi/libc/mem.axle

@link_name("malloc")
native fn __libc_malloc(bytes : i64) : ptr;

@link_name("free")
native fn __libc_free(p : ptr) : void;

@link_name("memcpy")
native fn __libc_memcpy(dst : ptr, src : ptr, n : i64) : ptr;

@link_name("strlen")
native fn __libc_strlen(s : ptr) : i64;
```

**Sémantique côté sema/codegen** :
- Pas de mangling (le symbole résolu côté linker est exactement `link_name`).
- Pas de wrapper Rust attendu (le build.rs ignore ces déclarations dans la validation de
  coherence).
- Pas de marshal AxleString — l'argument `ptr` est passé tel quel.

**Implémentation** :
1. Sema (`hir_builder/native_fn.rs`) : lit l'attribut `@link_name`, stocke dans `HirFunction::ffi_symbol = Some(link_name)` au lieu de `Some(stdlib_symbol::mangle(...))`.
2. Codegen (`hir_codegen/functions.rs`) : émet `declare ptr @malloc(i64)` directement.
3. `build.rs` (`native_scan.rs`) : skip les `native fn` portant `@link_name` (pas de coherence
   check Rust requis).

C'est **un seul attribut**, ~50 LoC de changements sema + codegen + build.rs. C'est la primitive
qui débloque toute la suite.

#### Liste des bindings libc proposés (extrait — détail en §7.1)

```
// mem.axle
@link_name("malloc")   native fn malloc(n : i64) : ptr;
@link_name("calloc")   native fn calloc(n : i64, sz : i64) : ptr;
@link_name("realloc")  native fn realloc(p : ptr, n : i64) : ptr;
@link_name("free")     native fn free(p : ptr) : void;
@link_name("memcpy")   native fn memcpy(dst : ptr, src : ptr, n : i64) : ptr;
@link_name("memset")   native fn memset(p : ptr, c : i32, n : i64) : ptr;
@link_name("memmove")  native fn memmove(dst : ptr, src : ptr, n : i64) : ptr;
@link_name("memcmp")   native fn memcmp(a : ptr, b : ptr, n : i64) : i32;

// fs.axle
@link_name("open")     native fn open(path : ptr, flags : i32, mode : i32) : i32;
@link_name("close")    native fn close(fd : i32) : i32;
@link_name("read")     native fn read(fd : i32, buf : ptr, n : i64) : i64;
@link_name("write")    native fn write(fd : i32, buf : ptr, n : i64) : i64;
@link_name("lseek")    native fn lseek(fd : i32, off : i64, whence : i32) : i64;
@link_name("unlink")   native fn unlink(path : ptr) : i32;

// time.axle
@link_name("clock_gettime") native fn clock_gettime(clk : i32, ts : ptr) : i32;
@link_name("nanosleep")     native fn nanosleep(req : ptr, rem : ptr) : i32;

// proc.axle
@link_name("getpid")   native fn getpid() : i32;
@link_name("getppid")  native fn getppid() : i32;
@link_name("getcwd")   native fn getcwd(buf : ptr, sz : i64) : ptr;
@link_name("chdir")    native fn chdir(path : ptr) : i32;
@link_name("getenv")   native fn getenv(name : ptr) : ptr;

// socket.axle
@link_name("socket")    native fn socket(domain : i32, type : i32, proto : i32) : i32;
@link_name("connect")   native fn connect(s : i32, addr : ptr, len : i32) : i32;
@link_name("bind")      native fn bind(s : i32, addr : ptr, len : i32) : i32;
@link_name("listen")    native fn listen(s : i32, backlog : i32) : i32;
@link_name("accept")    native fn accept(s : i32, addr : ptr, len : ptr) : i32;
@link_name("send")      native fn send(s : i32, buf : ptr, n : i64, flags : i32) : i64;
@link_name("recv")      native fn recv(s : i32, buf : ptr, n : i64, flags : i32) : i64;

// math.axle (libm)
@link_name("sin")    native fn sin(x : f64) : f64;
@link_name("cos")    native fn cos(x : f64) : f64;
@link_name("exp")    native fn exp(x : f64) : f64;
@link_name("log")    native fn log(x : f64) : f64;
@link_name("pow")    native fn pow(b : f64, e : f64) : f64;
@link_name("sqrt")   native fn sqrt(x : f64) : f64;
@link_name("atan2")  native fn atan2(y : f64, x : f64) : f64;
```

#### Comment l'AbiResolver le voit

Aujourd'hui (`stdlib_metadata.rs`) le mapping va vers
`__axle_stdlib_<stem>_<symbol>`. Pour `@link_name`, on ajoute un cas dans `AbiResolver` :
si la fn HIR a `ffi_symbol = Some("malloc")` non-prefixé `__axle_stdlib_*` ni `__axle_runtime_*`,
on l'émet tel quel. Très peu invasif.

### 2.5 ABI string : moderne `{ptr, len, cap}` ou rester C-string ?

C'est une décision charnière, déjà documentée dans `marshal.rs` :

> Returning or accepting a multi-word aggregate (`{ ptr, len }`) by value through `extern "C"`
> triggers Windows x64's hidden `sret` / by-pointer ABI for ≥ 16-byte aggregates, which LLVM
> does **not** match — it emits direct register passes.

C'est le problème historique : LLVM et Rust ABI Windows x64 disagree sur les structs ≥ 16 bytes
par valeur. La solution actuelle (`AxleString` = `i8*` null-term seul) a deux conséquences :

1. **strlen() implicite** à chaque opération qui a besoin de la longueur (cf. `s.len()`).
2. **Pas de slicing zero-copy** — `s[a..b]` doit toujours allouer une nouvelle string.

**Proposition cible** : ABI string `{ptr, len}` passé par **pointeur** (pas par valeur), comme
le fait déjà `StringStruct` côté runtime FFI pour les conversions. Concrètement :

```axle
type StringView = { ptr : ptr, len : i64 }   // passé par valeur entre Axle fns
                                              // (pas de FFI cross-langage ici, juste Axle→Axle)
type String     = { ptr : ptr, len : i64 }   // owned, libéré par drop
```

Pour FFI vers libc (qui veut des C-strings), on a une fonction d'adaptation :
```axle
fn String.toCString(self) : ptr {
    // garantit null-term, alloue si nécessaire
}
```

**Migration progressive** :
- Phase 1 : on garde `AxleString` côté boundary FFI (compat) mais on introduit `StringView`
  comme représentation native Axle.
- Phase 4 : tout user-Axle utilise `StringView`/`String`. Les FFI qui restent (regex, sockets)
  adaptent à `AxleString` au boundary.

### 2.6 Types HIR touchés

Pour supporter pleinement la migration :

| Type HIR | Statut actuel | Modification requise |
|---|---|---|
| `HirType::String` | présent | renommer en `HirType::CString` (legacy) ; introduire `HirType::StringSlice { len_known: Option<u64> }` |
| `HirType::User(TypeId)` | présent | (rien — déjà OK pour les nouveaux types) |
| `HirType::HeapOwned(Box<T>)` | présent | (rien) |
| `HirType::Borrow(Box<T>)` | présent | (rien) |
| `HirType::Ptr<T>` | **absent** | **ajouter** — raw pointer. Sema rejet hors `unsafe` |
| `HirType::Slice { elem, len_runtime }` | **absent** | **ajouter** — `{ptr, len}` paire |
| `HirType::TypeParam(u32)` | présent | (rien) |

Pour les **generics bounds** (blocker #4) :

| Élément HIR | Statut | Modification |
|---|---|---|
| `HirClassExport::generic_params : Vec<String>` | présent | étendre en `Vec<TypeParamDecl>` où `TypeParamDecl { name: String, bounds: Vec<InterfaceRef> }` |

Pour le `hashCode` synthétisé (blocker #10) :

- Aucun changement HIR strict requis.
- Codegen :
  - Au site `HashMap<K, V>` instancié avec `K = i32`, le codegen route le hash vers
    `__axle_stdlib_hashing_hashI32` (à créer en Axle pur dans `text/hashing.axle`).
  - Au site `K = string`, route vers `__axle_stdlib_hashing_fnv1aBytes`.
  - Au site `K = i64`, route vers `__axle_stdlib_hashing_hashI64`.
  - Au site `K = MyClass` (handle i64), route vers le hash de l'adresse (ou
    `Object.hashCode()` si défini par le user). **Cas réservé Phase 5**.

### 2.7 Sema accepte-t-il les calls directs à malloc/free ?

**Aujourd'hui** : non, `malloc` est résolu via `fn_name::MALLOC = "malloc"` et codegen émet
le call avec le symbole tel quel — **mais** ce n'est fait que pour les call sites *internes*
au codegen (e.g. `build_malloc` lors d'un `new` heap). User-code ne peut pas écrire
`malloc(16)` car sema ne connaît pas `malloc` comme symbole résolvable.

**Cible** : avec `@link_name`, le user (ou plus précisément le user-de-stdlib qui écrit
`std/ffi/libc/mem.axle`) déclare `native fn malloc(...)` ; sema le résout normalement
comme n'importe quelle fn. Codegen voit le `ffi_symbol = Some("malloc")` et émet la
déclaration LLVM directe. Aucun chemin spécial supplémentaire.

---

## §3 Plan algorithmique

### 3.1 Ordre de migration (par classe)

Choix : **facile → difficile**, **autonome → dépendant**. Chaque étape valide le pipeline pour
la suivante. **Toujours** garder le natif Rust comme fallback pendant la migration ; suppression
ne se fait qu'après tests verts.

```
Phase 0 : exposition libc minimale (sans migration)
  ↓
Phase 1 : migration triviale A-grade (modules sans deps externes)
  ↓
Phase 2 : exposition StringBuilder + Vec<i8>
  ↓
Phase 3 : migration B-grade (string ops + parsers)
  ↓
Phase 4 : générics Vec<T> et HashMap<K,V> Axle pur
  ↓
Phase 5 : nettoyage et features bonus (LinkedList, BTreeMap, ...)
```

#### Détail Phase 1 — classes faciles (A-grade)

| Étape | Module | Sources | Cible Axle | Effort |
|---|---|---|---|---|
| 1a | `core/bits` | 159 LoC | 80 LoC (intrinsics LLVM via `ffi/llvm/bits.axle`) | S |
| 1b | `core/ascii` | 144 LoC | déjà 25 LoC, on étend à 80 LoC | S |
| 1c | `core/checks` | 220 LoC | 120 LoC (pur Axle) | S |
| 1d | `text/hashing` | 100 LoC | 50 LoC (Axle pur, équivalent strict) | S |
| 1e | `text/checksum` | 110 LoC | 70 LoC (Axle pur) | S |
| 1f | `numeric/math` constants + abs/min/max | ~150 LoC | 60 LoC | S |
| 1g | `numeric/random` | 176 LoC | 100 LoC (xoshiro256** + seed via libc) | M |
| 1h | `time/datetime` | 414 LoC | 250 LoC (algos Hinnant en pur Axle) | M |

**Critère succès Phase 1** : suppression de **~1 500 LoC** Rust natif, ajout **~700 LoC** Axle.

#### Détail Phase 2 — primitives StringBuilder

```
Étape 2a : implémenter Vec<i8> en Axle pur (gated sur ptr + unsafe block)
Étape 2b : implémenter StringBuilder en Axle pur (wrap Vec<i8>)
Étape 2c : exposer StringBuilder à user-code (auto-import)
```

#### Détail Phase 3 — B-grade

| Étape | Module | Notes |
|---|---|---|
| 3a | `text/escape` | Use StringBuilder, scan + replace |
| 3b | `text/encoding` (base64/hex) | StringBuilder |
| 3c | `text/uuid` | xoshiro256** déjà migré + StringBuilder hex |
| 3d | `text/version` | parseur SemVer en Axle |
| 3e | `text/url` | parseur URL en Axle |
| 3f | `text/csv` | parseur ligne-par-ligne |
| 3g | `text/json` | validateur récursif |
| 3h | `text/boxing` (parseInt/parseLong) | délègue à `__libc_strtol` |
| 3i | `text/text` (substring/trim/replace) | StringView + StringBuilder |
| 3j | `io/path` | manipulation string (Axle pur) |
| 3k | `system/cli`, `system/log` | Axle pur |
| 3l | `numeric/math` transcendantes | délégation directe libm |

#### Détail Phase 4 — collections génériques

```
Étape 4a : Vec<T> en Axle pur (cap=8, doubling)
  - dépend de : ptr + unsafe + hash synthétisé par codegen
  - source : axle/collections/vec/vec.axle (~250 LoC)
  - tests : tous les samples ArrayList existants doivent passer

Étape 4b : HashMap<K, V> en Axle pur (Robin-Hood, FNV)
  - dépend de : Vec<T> + hashCode synthétisé par codegen
  - source : axle/collections/hash_map/hash_map.axle (~300 LoC)
  - tests : tous les samples HashMap existants

Étape 4c : HashSet<T> = HashMap<T, ()> via type alias
  - 50 LoC
```

#### Détail Phase 5 — bonus

| Étape | Module | Notes |
|---|---|---|
| 5a | `io/buffered` | BufferedReader/Writer composé de libc read + Vec<i8> |
| 5b | `io/streams` | FileInputStream/OutputStream |
| 5c | `net/socket` | sur libc |
| 5d | `net/http` | parseur HTTP en Axle |
| 5e | `net/inet` | parse IPv4 |
| 5f | `system/process` | argv/cwd/env via libc |
| 5g | `system/env` | via libc |
| 5h | `system/sysinfo` | sysconf |
| 5i | `system/system` | osName via cfg (gated #9) |
| 5j | Containers bonus : `LinkedList<T>`, `Deque<T>`, `BTreeMap<K,V>`, `BitSet` | optionnel |

### 3.2 Pour chaque migration : équivalence sémantique

Exemple détaillé : `text/checksum.crc32`.

**Avant** (`native/text/checksum.rs:31-38`) :
```rust
fn crc32_update_inner(seed: u32, data: &[u8]) -> u32 {
    let table = crc32_table();
    let mut c = !seed;
    for &b in data {
        c = table[((c ^ b as u32) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}
```

**Après** (`axle/text/checksum.axle`) :
```axle
const CRC32_POLY : u32 = 0xedb88320

// Table générée une fois lazy. En Axle aujourd'hui pas de OnceLock,
// alors on l'initialise dans une fn idempotente protégée par un flag global.
let crc32_table_initialized : bool = false
let crc32_table : i32[256] = [0]  // statiquement alloué

fn crc32_init_table() : void {
    if (crc32_table_initialized) { return }
    for (i in 0..256) {
        let c : u32 = i as u32
        for (k in 0..8) {
            if ((c & 1) != 0) {
                c = (c >> 1) ^ CRC32_POLY
            } else {
                c = c >> 1
            }
        }
        crc32_table[i] = c as i32
    }
    crc32_table_initialized = true
}

fn crc32Update(seed : i64, data : StringView) : i64 {
    crc32_init_table()
    let c : u32 = !((seed as u32))
    for (i in 0..data.len) {
        let b : u32 = __byte_at(data.ptr, i) as u32      // lecture byte (gated #12)
        c = (crc32_table[((c ^ b) & 0xff) as i32] as u32) ^ (c >> 8)
    }
    return (!c) as i64
}
```

**Vérification d'équivalence** :
- Même polynôme.
- Même table.
- Même boucle.
- Même résultat à la lettre.
- Test connus : `crc32("") == 0`, `crc32("123456789") == 0xCBF43926` — préservés par tests
  existants côté `tests/samples/compile_pass/stdlib/text/`.

**Arbre d'appel après migration** :
```
user.axle: let v = crc32(data)
  → crc32Update(0, data)
    → crc32_init_table() [no-op si déjà init]
    → boucle Axle pure (inlinable par LLVM)
    → return
```

**Arbre d'appel avant** :
```
user.axle: let v = crc32(data)
  → call FFI __axle_stdlib_checksum_crc32
    → AxleString::as_str() [decode null-term]
    → bytes loop in Rust
    → return i64
```

Pas de différence sémantique observable. Le test existant continue de passer.

### 3.3 Hash function : choix justifié

**Options** :
| Algo | LoC | Vitesse (cycles/byte) | Determ. | Sécurité HashDoS |
|---|---|---|---|---|
| FNV-1a 64 | 5 | ~3 | ✓ | ✗ (faible) |
| djb2 | 4 | ~2 | ✓ | ✗ |
| wyhash | ~50 | ~0.4 | seed-able | ✓ avec seed |
| ahash | ~200 | ~0.3 | seed-able | ✓ avec seed |
| SipHash 1-3 | ~80 | ~1.5 | seed-able | ✓ |
| MurmurHash3 | ~40 | ~0.8 | ✓ | ✗ |

**Décision** : **wyhash en production, FNV-1a en mode test**.

Justification :
- **FNV-1a** : assez bon pour clés courtes, déterministe (tests stables), 5 LoC.
- **wyhash** : excellent débit (clé > 16 bytes), seed initialisable depuis clock, simple à
  porter (~50 LoC Axle), domaine public (auteur Wang Yi).
- **PAS ahash** : dépend de SIMD intrinsics, hors-périmètre Axle pur aujourd'hui.
- **PAS SipHash** : trop lourd pour le débit visé.

**Implémentation** :
```axle
// axle/collections/hashing/hashers.axle

const WY_P0 : u64 = 0xa0761d6478bd642f
const WY_P1 : u64 = 0xe7037ed1a0b428db
const WY_P5 : u64 = 0xeb44accab455d165

// Mul 64x64 → 128 ; XOR des moitiés. Approche wyhash _wymix.
fn wymix(a : u64, b : u64) : u64 {
    // mul128 → (lo, hi) ; retour lo ^ hi.
    let lo : u64 = a *. b              // mul wrapping (gated sur op explicit, sinon utiliser __mul_lo)
    let hi : u64 = __mul_hi_u64(a, b)  // intrinsic LLVM
    return lo ^ hi
}

fn wyhash_bytes(data : ptr, len : i64, seed : u64) : u64 {
    let s : u64 = seed ^ WY_P0
    // ... boucle complète ; reproduire l'algorithme officiel
}
```

**Mode déterministe pour tests** : compile-time const `HASH_SEED = if (cfg.test) 0 else 0xdeadbeef`.
On peut commencer avec FNV-1a non-seedé et upgrader plus tard.

### 3.4 Allocation strategy par collection

Décisions par défaut :

| Collection | Allocation par défaut | Promotion arena possible ? |
|---|---|---|
| `HashMap<K, V>` | Heap (refcount si `shared<HashMap>`) | Oui si escape analysis prouve qu'elle ne fuit pas hors d'une fn |
| `Vec<T>` | Heap | Oui (idem) |
| `HashSet<T>` | Heap | Oui |
| `StringBuilder` | Heap, mais... | Oui — souvent local à une fn (concat de logs) |
| `String` (owned) | Heap | Oui si court-vivante |

**Mécanisme** (existant côté codegen, à étendre) :
- `escape-promote.rs` (transforms/) marque une variable comme arena-promotable si elle ne fuit
  pas le scope.
- L'allocation interne du `HashMap` (buckets) doit passer par une primitive de l'IR qui prend
  un *allocator handle* en argument.
- Pseudo-code :
  ```axle
  class HashMap<K, V> {
      buckets: ptr<Bucket<K, V>>,
      alloc:   Allocator,   // tag : heap | arena | shared
      ...
      
      fn put(self, k : K, v : V) : void {
          // ...
          if (rehash_needed) {
              let new_buf = alloc_for(self.alloc, sizeof(Bucket) * new_cap)
              // ...
              dealloc_for(self.alloc, self.buckets, sizeof(Bucket) * self.cap)
              self.buckets = new_buf
          }
      }
  }
  ```
  
**`alloc_for` dispatch** (généré par codegen monomorphisation par tag d'allocateur) :
```
fn alloc_for(a : Allocator, sz : i64) : ptr {
    match a {
        Heap   => __libc_malloc(sz)
        Arena  => __axle_arena_allocate(sz)
        Shared => __axle_shared_alloc(sz)
    }
}
```

Pour la version MVP de la migration : on commence par **heap-only** (toutes les collections
allouent via `__libc_malloc`). La promotion arena vient en Phase 5.

**Ownership-correctness du rehash** : à chaque rehash :
1. malloc d'un nouveau buffer
2. copier (memcpy) les anciennes paires (K, V) — **sans incrémenter de refcount K ou V** si ils
   sont primitifs ; si K ou V sont `shared<X>`, codegen génère un loop avec `refcount_inc` pour
   chacun. Pour MVP, on restreint d'abord aux 4 mono-dims primitifs.
3. free de l'ancien buffer (mais **pas** des éléments — c'est juste le tableau de slots).

Si K ou V sont des `shared<MyClass>`, le rehash devient :
```
for each occupied bucket b in old :
    refcount_inc(b.value)   // si V est shared
    install b dans new
refcount_dec(old.???)        // PAS de refcount sur les slots morts — ils ont déjà été comptés
free(old)
```

Mais **on commence par interdire** `shared<X>` comme V ou K dans HashMap au stade MVP (sema E0XXX
"shared value type not supported in collections yet"). On élargit en Phase 5.

---

## §4 Blockers langage (à NE PAS implémenter dans ce ticket, juste lister)

Liste exhaustive des features nécessaires. Pour chaque : description, impact, suggestion.

### 4.1 `@link_name` attribute sur `native fn`

**Description** : permettre `@link_name("malloc") native fn malloc(n: i64) : ptr;` qui résout
directement au symbole linker sans wrapping Rust.

**Impact** : **bloquant** pour toute la migration. Sans ça, chaque libc call passe encore
par un wrapper Rust.

**Suggestion d'implémentation** :
1. Parser : un attribut `@<ident>(<string>)` avant `native fn`. Stockage dans `AstFunction::attrs`.
2. AST → HIR : si attribute `link_name`, override `HirFunction::ffi_symbol` avec la valeur.
3. Codegen : si `ffi_symbol` n'a pas le prefix `__axle_stdlib_` ni `__axle_runtime_`, émettre
   le LLVM extern tel quel.
4. `axle_stdlib/build.rs::native_scan` : si le `native fn` a `@link_name`, skip la coherence
   check côté Rust (pas de Rust attendu pour ces fns).

**Effort estimé** : 1-2 jours de dev. ~60 LoC sema + ~30 LoC codegen + ~20 LoC build.rs.

### 4.2 Type `ptr` (raw pointer)

**Description** : un type Axle opaque représentant `*mut void` au niveau LLVM. Aucune
opération dessus sauf cast vers `ptr<T>` typé et load/store explicites.

**Impact** : **bloquant** pour libc bindings (read/write/socket prennent des buffers).

**Suggestion** :
1. AST : `ptr` token, `ptr<T>` syntax.
2. HIR : ajouter `HirType::Ptr(Option<Box<HirType>>)` (None = opaque, Some = typé).
3. Sema : interdit toute op sauf passing, cast, return.
4. Codegen : `Ptr` → `ptr` LLVM (opaque), `Ptr<T>` → `ptr` LLVM (typage côté Axle uniquement).

**Effort** : 2-3 jours. La maj des visitors HIR est mécanique.

### 4.3 `unsafe { ... }` block

**Description** : bloc qui autorise (a) dérefencement de `ptr`, (b) cast pointer-as-i64, (c)
arithmétique de pointeur, (d) skip bounds check sur arrays.

**Impact** : **bloquant** pour HashMap/Vec (buckets accédés par offset arithmétique).

**Suggestion** :
1. Parser : `unsafe { stmt* }` keyword + bloc.
2. HIR : `HirStmt::UnsafeBlock(Vec<HirStmt>)` ou flag de contexte propagé.
3. Sema : autorise les ops mémoire dans le bloc.
4. Codegen : émet tel quel, pas de bounds check.

**Effort** : 2-3 jours.

### 4.4 Generics bounds via interface dispatch

**Description** : `class HashMap<K : Hashable, V> { ... }` où `Hashable` est une interface
avec `hashCode() : i64`.

**Impact** : permet `HashMap` vraiment générique. **Mais** alternative simpler en 4.10.

**Suggestion** : voir 4.10 — préférable.

### 4.5 `cfg(unix)` / `cfg(windows)`

**Description** : conditional compilation sur attributs `@cfg`.

**Impact** : **bloquant Phase 5** pour `system/system.axle` (osName, pathSeparator).

**Suggestion** :
```axle
@cfg(unix)
native fn open(...) : i32;

@cfg(windows)
@link_name("_open")
native fn open(...) : i32;
```

Sema : si attribute `cfg`, ignorer la déclaration sur la mauvaise target. Codegen idem.

**Effort** : 1 jour. ~30 LoC sema + ~20 LoC build pipeline.

### 4.6 String mutables (`StringBuilder`) — **PAS un blocker langage, juste impl**

C'est une class écrite en Axle, gated sur `ptr` + `unsafe`. Une fois 4.2 + 4.3 dispo, juste
350 LoC d'Axle à écrire dans `axle/collections/string_builder/`.

### 4.7 Iteration des bytes d'une string

**Description** : `s.bytes() -> i8[]` ou `s.bytes_at(i : i64) : i8`.

**Impact** : **bloquant** pour parsers (CSV, JSON, regex hand-rolled, URL).

**Suggestion** : si la string Axle migre vers `{ptr, len}` (cf. §2.5), l'opération devient
`unsafe { __byte_at(s.ptr, i) }`. Un built-in `string.byteAt(i : i64) : i32` qui retourne
le byte (0..255) suffit.

**Effort** : 0.5 jour (juste un built-in).

### 4.8 `hashCode` synthétisé par codegen

**Description** : au site d'instantiation `HashMap<K, V>`, le codegen connaît la mono-dimension
de K (i32 / i64 / f64 / string) et insère l'appel hash approprié.

**Impact** : permet de faire les `HashMap` génériques sans nécessiter d'interface dispatch.

**Suggestion** :
- Au site `HashMap<string, _>.put(k, _)`, codegen sait que K=string. Au lieu d'appeler
  `K.hashCode()` (qui n'existe pas), il appelle directement `__axle_stdlib_hashing_fnv1aBytes`.
- Mécanisme : Axle source écrit `__monomorphic_hash<K>(k)` ; codegen substitue selon la mono-
  dim de K (table 4-entrées).

**Effort** : 1-2 jours, sémantique nouvelle mais bien cernée.

### 4.9 Const generics — **NON requis** pour MVP

Voir §1.3 #7. À mémoriser, pas urgent.

### 4.10 Cross-module FFI resolution

**Description** : un `native fn malloc(...)` déclaré dans `std/ffi/libc/mem.axle` doit être
appelable depuis `std/collections/hash_map/hash_map.axle` via `use std::ffi::libc::mem::malloc;`.

**Impact** : architecture.

**Suggestion** : déjà partiellement supporté (cf. `stdlib_class::synthesize_module_namespace`).
Quelques ajustements pour les fns sans wrapper Rust.

**Effort** : 0.5 jour.

---

## §5 Plan d'implémentation ordonné par étapes

### Étape 0 — Préparation (NO migration yet)

**Objectif** : poser les fondations sans toucher au natif existant.

| Sous-tâche | Effort | Validation |
|---|---|---|
| 0.1 Implémenter blocker 4.1 (`@link_name`) | 2j | Test : `@link_name("getpid") native fn getpid() : i32;` compile et tourne ; exit code = pid |
| 0.2 Créer `axle/ffi/libc/mem.axle` avec malloc/free/memcpy/memset/strlen | 1j | Test : `let p = malloc(16); free(p)` |
| 0.3 Implémenter blocker 4.7 (byteAt) | 0.5j | `let s = "abc"; assert(s.byteAt(0) == 97)` |
| 0.4 Doc : `crates/axle_stdlib/axle/ffi/README.md` | 0.5j | — |

**Critère succès étape 0** : libc bindings disponibles, **rien de migré encore**. Tous les
tests existants verts.

### Étape 1 — Migration A-grade (modules triviaux)

**Approche** : pour chaque module, ajouter le `.axle` pur AVANT de retirer le Rust. Tester
côte-à-côte. Retirer le Rust quand tests verts.

| Sous-tâche | Effort | Validation |
|---|---|---|
| 1.1 Migrer `core/bits` (intrinsics LLVM) | 2j | Suite `compile_pass/stdlib/core/bits_*.axle` verte |
| 1.2 Migrer `core/ascii` | 0.5j | Tests core/ascii verts |
| 1.3 Migrer `core/checks` | 1j | Tests core/checks verts |
| 1.4 Migrer `text/hashing` | 0.5j | Tests + vecteurs FNV-1a connus (cf. tests Rust actuels) |
| 1.5 Migrer `text/checksum` | 0.5j | CRC32("") == 0, CRC32("123456789") == 0xCBF43926 |
| 1.6 Migrer `numeric/math` const + abs/min/max | 1j | Tests math basiques |
| 1.7 Migrer `numeric/random` (xoshiro256**) | 2j | Tests random : seed déterministe → séquence connue |
| 1.8 Migrer `time/datetime` (Hinnant) | 3j | LocalDateTime.fromEpochMillis / toString aller-retour |

**Fallback Rust gardé** : oui, sous flag `--cfg use_legacy_native_math` etc. Une fois A-grade
stable, on supprime.

**Critère succès** : 6-7 fichiers `.rs` supprimés, ~1 500 LoC Rust de moins. Tous tests verts.

### Étape 2 — Vec<T> en Axle

**Objectif** : pré-requis StringBuilder.

| Sous-tâche | Effort | Validation |
|---|---|---|
| 2.1 Implémenter blocker 4.2 (`ptr` type) | 3j | `ptr` accepté dans signature, codegen émet pointer LLVM |
| 2.2 Implémenter blocker 4.3 (`unsafe { }`) | 3j | `unsafe { ... }` parse, sema autorise raw ops dans |
| 2.3 Implémenter blocker 4.10 (resolve cross-module FFI) | 0.5j | Tests : `use std::ffi::libc::mem::malloc;` resolve |
| 2.4 Implémenter blocker 4.8 (hashCode synthétisé) | 2j | Mais utilisé seulement en Phase 4 ; on l'introduit ici pour le générique |
| 2.5 Écrire `axle/collections/vec/vec.axle` | 3j | API : new, push, get, set, len, capacity, clear |
| 2.6 Smoke tests Vec<i32>, Vec<i64>, Vec<string> | 1j | Suite parallèle aux tests ArrayList existants |

**Vec<T> ne remplace pas ArrayList immédiatement** : c'est une feature séparée d'abord
(dans `std/collections/vec/`). On laisse ArrayList natif tourner. Une fois Vec stable, on
réécrit ArrayList comme alias / wrapper Axle qui délègue à Vec<T>.

### Étape 3 — StringBuilder + migration B-grade string ops

| Sous-tâche | Effort | Validation |
|---|---|---|
| 3.1 Écrire `axle/collections/string_builder/string_builder.axle` (wrap Vec<i8>) | 2j | API : new, append, appendChar, appendInt, build, length, clear |
| 3.2 Migrer `text/escape` (HTML/SQL/Shell) | 1j | Tests vecteurs connus |
| 3.3 Migrer `text/encoding` (base64/hex) | 1j | Base64 vecteurs RFC 4648 |
| 3.4 Migrer `text/uuid` | 0.5j | Format hex valide |
| 3.5 Migrer `text/url` | 1j | Tests parsing URLs |
| 3.6 Migrer `text/version` (SemVer) | 1j | Cas standards SemVer.org |
| 3.7 Migrer `text/csv`, `text/json` | 2j | Vecteurs tests + JSON validator |
| 3.8 Migrer `text/boxing` (parseInt/parseLong via __libc_strtol) | 1j | Tests parseInt overflow/underflow |
| 3.9 Migrer `text/text` (substring/trim/replace) | 2j | Tests existants stdlib/text |
| 3.10 Migrer `io/path` | 1j | Tests existants stdlib/io |
| 3.11 Migrer `numeric/math` transcendantes (libm direct) | 0.5j | sin/cos/exp/log tests |

**Critère succès** : ~10 fichiers `.rs` supprimés, ~3 000 LoC Rust en moins.

### Étape 4 — HashMap<K, V> en Axle

| Sous-tâche | Effort | Validation |
|---|---|---|
| 4.1 Écrire `axle/collections/hashing/hashers.axle` (wyhash) | 2j | Vecteurs wyhash standard |
| 4.2 Écrire `axle/collections/hash_map/hash_map.axle` (Robin-Hood) | 5j | API HashMap : put/get/remove/contains/size/clear |
| 4.3 Test mono-T : `HashMap<i32, i32>`, `<i64, i64>`, `<string, i64>`, `<string, string>` | 2j | Suite parallèle aux tests existants |
| 4.4 Écrire `axle/collections/hash_set/hash_set.axle` (alias) | 0.5j | Tests HashSet |
| 4.5 Bascule : `std::collections::HashMap` du prelude pointe vers la version Axle | 0.5j | Smoke test |

**Garde le natif comme fallback** sous flag `--cfg native_hashmap`. Une fois stable, suppression.

### Étape 5 — IO, Net, System

| Sous-tâche | Effort |
|---|---|
| 5.1 Refactor `axle_runtime::syscall` (cf. roadmap §3.4) | 3j |
| 5.2 Migrer `io/file`, `io/buffered`, `io/streams` | 4j |
| 5.3 Migrer `net/socket`, `net/http`, `net/inet` | 5j |
| 5.4 Migrer `system/process`, `system/env`, `system/sysinfo`, `system/log`, `system/cli` | 4j |

### Étape 6 — Cleanup et garde-fou final

| Sous-tâche | Effort |
|---|---|
| 6.1 Supprimer tous les `--cfg use_legacy_native_*` flags | 1j |
| 6.2 Audit final : qu'est-ce qui reste en Rust ? Doit être : runtime + atomics + locks + threads + channels + regex + ~10 fns spawn glue | 0.5j |
| 6.3 Documenter §6 invariants stdlib ↔ runtime | 1j |
| 6.4 Benchmarks comparatifs avant/après sur 5 workloads canoniques | 2j |

**Critère succès final** : ~7 000 LoC Rust supprimés, ~5 500 LoC Axle ajoutés. Tous tests verts.
Perfs égales ou supérieures sur tous les benchmarks.

---

## §6 Invariants stdlib ↔ runtime

### 6.1 Ce que le runtime DOIT garder

Le **runtime** (`axle_runtime/`) doit ne contenir que :

1. **Primitives mémoire bas niveau** :
   - `arena_alloc` / `arena_reset` / `arena_free_all` — bump allocator
   - `shared_alloc` / `shared_free` / `refcount_inc` / `refcount_dec` — refcount
   - `huge_alloc` / `huge_calloc` — mmap large pages
   - `raw_alloc` / `raw_free` — libc malloc wrapper interne

2. **Primitives sync** :
   - `mutex_lock` / `mutex_unlock` — futex/SRWLOCK
   - `parking_lot` wrappers pour `Mutex<T>`, `Condvar`, `RawRwLock`

3. **Primitives thread** :
   - `spawn_i64` / `await_i64` — création OS thread + join
   - `threads_spawned()` flag pour lock elision

4. **ABI exception** :
   - `__axle_throw` (stash dans slot thread-local)
   - `axle_has_exception` / `axle_take_exception` / `axle_unhandled_exception`
   - `axle_native_throw` (entry point depuis FFI natif)
   - `axle_register_exception_class` (registre populé au prologue de main)

5. **Conversions ABI primitives** :
   - `axle_printf_*` (5 variantes typées)
   - `axle_i64_to_string` / `axle_f64_to_string` / `axle_bool_to_string` / `axle_char_to_string`
   - `axle_string_concat`
   - **Note** : à terme, `i64_to_string` etc. peuvent être migrés en Axle pur (Phase 5+) si
     StringBuilder permet le formatage entier.

6. **Marshal types** :
   - `AxleString` (gardé pendant la migration pour compat ; supprimable à la fin Phase 5
     si tous les FFI passent à `{ptr, len}`)
   - `AxleException` ZST stub

7. **Atomics + Channels** (jusqu'à preuve qu'on peut faire mieux en Axle pur) :
   - `AtomicI32/I64/Bool`
   - `crossbeam_channel` wrapper

8. **Regex** (wrap du crate `regex`) :
   - jusqu'à ce qu'on ait un automaton pur en Axle (jamais ?)

### 6.2 Ce que le runtime NE DOIT PAS contenir

**Aucune** :
- logique de collection (HashMap, Vec, Set, etc.)
- parsing texte (JSON, CSV, URL, UUID, SemVer)
- string manipulation (substring, trim, replace, split)
- math (sauf adapter libm si pas exposé directement)
- escaping (HTML, SQL, shell)
- formatage (datetime, hex, base64)
- IO logique (BufferedReader, Scanner)
- net logique (HTTP parser)
- platform detection (osName, etc. — sauf cfg(unix|windows))

### 6.3 Règles claires pour décider futur

**Règle 1 — Est-ce un syscall ou une primitive runtime ?**  
Si oui → natif (peut rester en Rust dans le runtime).  
Si non → Axle.

**Règle 2 — Est-ce une opération de pure logique sur bytes/primitives ?**  
Si oui → Axle.  
Si non → voir règle 1.

**Règle 3 — Est-ce que ça nécessite un crate Rust externe non-trivialement remplaçable ?**  
(e.g., `regex`, `tokio`, complex cryptographers) → rester natif, mais isolé dans son propre
module `native/<group>/<name>.rs` avec FFI propre.

**Règle 4 — Est-ce une primitive ABI string/exception/marshal ?**  
Si oui → runtime.  
Sinon → stdlib.

**Règle 5 — Si une fonction côté `axle_runtime::syscall::*` est utilisée par plus d'un module
stdlib, c'est OK ; sinon elle peut migrer dans le module appelant.**

---

## §7 Annexes

### 7.1 Bindings libc proposés — signatures complètes

```axle
// ============================================================================
// axle/ffi/libc/mem.axle — Memory allocator
// ============================================================================

@link_name("malloc")
native fn malloc(bytes : i64) : ptr;

@link_name("calloc")
native fn calloc(nmemb : i64, sz : i64) : ptr;

@link_name("realloc")
native fn realloc(p : ptr, new_bytes : i64) : ptr;

@link_name("free")
native fn free(p : ptr) : void;

@link_name("memcpy")
native fn memcpy(dst : ptr, src : ptr, n : i64) : ptr;

@link_name("memmove")
native fn memmove(dst : ptr, src : ptr, n : i64) : ptr;

@link_name("memset")
native fn memset(dst : ptr, c : i32, n : i64) : ptr;

@link_name("memcmp")
native fn memcmp(a : ptr, b : ptr, n : i64) : i32;

// ============================================================================
// axle/ffi/libc/string.axle — Raw C-string ops (legacy compat)
// ============================================================================

@link_name("strlen")
native fn strlen(s : ptr) : i64;

@link_name("strcmp")
native fn strcmp(a : ptr, b : ptr) : i32;

@link_name("strncmp")
native fn strncmp(a : ptr, b : ptr, n : i64) : i32;

@link_name("strtol")
native fn strtol(s : ptr, endp : ptr, base : i32) : i64;

@link_name("strtod")
native fn strtod(s : ptr, endp : ptr) : f64;

@link_name("snprintf")
native fn snprintf(buf : ptr, n : i64, fmt : ptr, arg : i64) : i32;
// note : snprintf variadique → simplification : on expose seulement la version "1 arg i64"
// pour des cas controlled. Pour multi-arg, on appelle plusieurs snprintf sur StringBuilder.

// ============================================================================
// axle/ffi/libc/fs.axle — Filesystem syscalls (POSIX)
// ============================================================================

@cfg(unix)
@link_name("open")   native fn open(path : ptr, flags : i32, mode : i32) : i32;
@cfg(unix)
@link_name("close")  native fn close(fd : i32) : i32;
@cfg(unix)
@link_name("read")   native fn read(fd : i32, buf : ptr, n : i64) : i64;
@cfg(unix)
@link_name("write")  native fn write(fd : i32, buf : ptr, n : i64) : i64;
@cfg(unix)
@link_name("lseek")  native fn lseek(fd : i32, off : i64, whence : i32) : i64;
@cfg(unix)
@link_name("fstat")  native fn fstat(fd : i32, buf : ptr) : i32;
@cfg(unix)
@link_name("unlink") native fn unlink(path : ptr) : i32;
@cfg(unix)
@link_name("mkdir")  native fn mkdir(path : ptr, mode : i32) : i32;
@cfg(unix)
@link_name("rmdir")  native fn rmdir(path : ptr) : i32;
@cfg(unix)
@link_name("rename") native fn rename(old : ptr, new : ptr) : i32;
@cfg(unix)
@link_name("access") native fn access(path : ptr, mode : i32) : i32;

// Constants — POSIX
const O_RDONLY : i32 = 0
const O_WRONLY : i32 = 1
const O_RDWR   : i32 = 2
const O_CREAT  : i32 = 64
const O_TRUNC  : i32 = 512
const O_APPEND : i32 = 1024
const SEEK_SET : i32 = 0
const SEEK_CUR : i32 = 1
const SEEK_END : i32 = 2
const F_OK : i32 = 0
const R_OK : i32 = 4
const W_OK : i32 = 2
const X_OK : i32 = 1

// ============================================================================
// axle/ffi/libc/proc.axle
// ============================================================================

@link_name("getpid")    native fn getpid() : i32;
@link_name("getppid")   native fn getppid() : i32;
@link_name("getcwd")    native fn getcwd(buf : ptr, sz : i64) : ptr;
@link_name("chdir")     native fn chdir(path : ptr) : i32;
@link_name("getenv")    native fn getenv(name : ptr) : ptr;
@link_name("setenv")    native fn setenv(name : ptr, value : ptr, overwrite : i32) : i32;
@link_name("unsetenv")  native fn unsetenv(name : ptr) : i32;
@link_name("environ")   native fn environ_addr() : ptr; // pointeur vers environ global

// ============================================================================
// axle/ffi/libc/socket.axle
// ============================================================================

@link_name("socket")    native fn socket(dom : i32, type : i32, proto : i32) : i32;
@link_name("connect")   native fn connect(s : i32, addr : ptr, len : i32) : i32;
@link_name("bind")      native fn bind(s : i32, addr : ptr, len : i32) : i32;
@link_name("listen")    native fn listen(s : i32, backlog : i32) : i32;
@link_name("accept")    native fn accept(s : i32, addr : ptr, len : ptr) : i32;
@link_name("send")      native fn send(s : i32, buf : ptr, n : i64, flags : i32) : i64;
@link_name("recv")      native fn recv(s : i32, buf : ptr, n : i64, flags : i32) : i64;
@link_name("shutdown")  native fn shutdown(s : i32, how : i32) : i32;
@link_name("getsockopt") native fn getsockopt(s : i32, level : i32, opt : i32, val : ptr, len : ptr) : i32;
@link_name("setsockopt") native fn setsockopt(s : i32, level : i32, opt : i32, val : ptr, len : i32) : i32;
@link_name("getaddrinfo") native fn getaddrinfo(node : ptr, service : ptr, hints : ptr, res : ptr) : i32;
@link_name("freeaddrinfo") native fn freeaddrinfo(ai : ptr) : void;

const AF_INET   : i32 = 2
const AF_INET6  : i32 = 10
const SOCK_STREAM : i32 = 1
const SOCK_DGRAM  : i32 = 2

// ============================================================================
// axle/ffi/libc/time.axle
// ============================================================================

@link_name("clock_gettime") native fn clock_gettime(clk_id : i32, ts_out : ptr) : i32;
@link_name("nanosleep")     native fn nanosleep(req : ptr, rem : ptr) : i32;
@link_name("gettimeofday")  native fn gettimeofday(tv : ptr, tz : ptr) : i32;

const CLOCK_REALTIME  : i32 = 0
const CLOCK_MONOTONIC : i32 = 1

// ============================================================================
// axle/ffi/libc/math.axle — libm
// ============================================================================

@link_name("sin")   native fn sin(x : f64) : f64;
@link_name("cos")   native fn cos(x : f64) : f64;
@link_name("tan")   native fn tan(x : f64) : f64;
@link_name("asin")  native fn asin(x : f64) : f64;
@link_name("acos")  native fn acos(x : f64) : f64;
@link_name("atan")  native fn atan(x : f64) : f64;
@link_name("atan2") native fn atan2(y : f64, x : f64) : f64;
@link_name("sinh")  native fn sinh(x : f64) : f64;
@link_name("cosh")  native fn cosh(x : f64) : f64;
@link_name("tanh")  native fn tanh(x : f64) : f64;
@link_name("exp")   native fn exp(x : f64) : f64;
@link_name("log")   native fn log(x : f64) : f64;
@link_name("log2")  native fn log2(x : f64) : f64;
@link_name("log10") native fn log10(x : f64) : f64;
@link_name("pow")   native fn pow(b : f64, e : f64) : f64;
@link_name("sqrt")  native fn sqrt(x : f64) : f64;
@link_name("cbrt")  native fn cbrt(x : f64) : f64;
@link_name("hypot") native fn hypot(x : f64, y : f64) : f64;
@link_name("floor") native fn floor(x : f64) : f64;
@link_name("ceil")  native fn ceil(x : f64) : f64;
@link_name("trunc") native fn trunc(x : f64) : f64;
@link_name("round") native fn round(x : f64) : f64;
@link_name("fabs")  native fn fabs(x : f64) : f64;
@link_name("fmod")  native fn fmod(a : f64, b : f64) : f64;
```

### 7.2 APIs collections en pseudo-Axle (signatures)

```axle
// ============================================================================
// axle/collections/vec/vec.axle
// ============================================================================

class Vec<T> {
    data : ptr,   // raw pointer vers buffer T[]
    len  : i64,
    cap  : i64,

    constructor() {
        this.data = malloc(8 * sizeof_of<T>())   // INITIAL_CAP=8
        this.len = 0
        this.cap = 8
    }

    fn push(self, v : T) : void
    fn pop(self) : T throws IndexOutOfBoundsException
    fn get(self, i : i64) : T throws IndexOutOfBoundsException
    fn set(self, i : i64, v : T) : T throws IndexOutOfBoundsException
    fn removeAt(self, i : i64) : T throws IndexOutOfBoundsException
    fn indexOf(self, v : T) : i64
    fn contains(self, v : T) : boolean
    fn size(self) : i64
    fn capacity(self) : i64
    fn isEmpty(self) : boolean
    fn clear(self) : void
    fn reserve(self, additional : i64) : void
    fn shrinkToFit(self) : void
    
    // intrinsic du codegen : retourne sizeof(T) en bytes
    @builtin native fn sizeof_of<T>() : i64;
}

// ============================================================================
// axle/collections/hash_map/hash_map.axle
// ============================================================================

class HashMap<K, V> {
    buckets : ptr,
    cap     : i64,    // toujours puissance de 2
    len     : i64,
    tombstones : i64,

    constructor() {
        this.cap = 16
        this.buckets = calloc(this.cap, bucket_sizeof<K, V>())
        this.len = 0
        this.tombstones = 0
    }

    fn put(self, k : K, v : V) : void
    fn get(self, k : K) : V throws NoSuchElementException
    fn getOrDefault(self, k : K, default : V) : V
    fn remove(self, k : K) : boolean
    fn containsKey(self, k : K) : boolean
    fn size(self) : i64
    fn isEmpty(self) : boolean
    fn clear(self) : void

    // intrinsics
    @builtin native fn bucket_sizeof<K, V>() : i64;
    @builtin native fn hash_of<T>(v : T) : i64;   // ← codegen substitue par mono-dim
}

// ============================================================================
// axle/collections/hash_set/hash_set.axle (alias / wrapper)
// ============================================================================

class HashSet<T> {
    inner : HashMap<T, i32>,   // V est un sentinel (1 si présent)
    
    constructor() { this.inner = new HashMap<T, i32>() }
    fn add(self, v : T) : boolean
    fn remove(self, v : T) : boolean
    fn contains(self, v : T) : boolean
    fn size(self) : i64
    fn isEmpty(self) : boolean
    fn clear(self) : void
}

// ============================================================================
// axle/collections/string_builder/string_builder.axle
// ============================================================================

class StringBuilder {
    inner : Vec<i8>,
    
    constructor() { this.inner = new Vec<i8>() }
    constructor(capacity : i64) {
        this.inner = new Vec<i8>()
        this.inner.reserve(capacity)
    }
    
    fn append(self, s : string) : StringBuilder
    fn appendChar(self, c : i32) : StringBuilder
    fn appendI32(self, v : i32) : StringBuilder
    fn appendI64(self, v : i64) : StringBuilder
    fn appendF64(self, v : f64) : StringBuilder
    fn appendBool(self, v : boolean) : StringBuilder
    fn length(self) : i64
    fn clear(self) : void
    fn build(self) : string    // moves the buffer ownership to the new String
}
```

### 7.3 Constantes centralisées

```axle
// axle/collections/vec/constants.axle
const VEC_INITIAL_CAP : i64 = 8
const VEC_GROWTH      : i64 = 2          // doubling

// axle/collections/hash_map/constants.axle
const HMAP_INITIAL_CAP    : i64 = 16
const HMAP_MAX_LOAD_NUM   : i64 = 7      // 7/8 = 0.875
const HMAP_MAX_LOAD_DEN   : i64 = 8
const HMAP_GROWTH         : i64 = 2
const HMAP_BUCKET_EMPTY   : i8  = 0
const HMAP_BUCKET_OCC     : i8  = 1
const HMAP_BUCKET_TOMB    : i8  = 2

// axle/collections/hashing/constants.axle
const FNV_OFFSET : u64 = 0xcbf29ce484222325
const FNV_PRIME  : u64 = 0x00000100000001b3
const WY_P0      : u64 = 0xa0761d6478bd642f
const WY_P1      : u64 = 0xe7037ed1a0b428db

// axle/primitive/constants.axle
const ARENA_ALIGN     : i64 = 16
const HEAP_MIN_BYTES  : i64 = 16
const PAGE_SIZE       : i64 = 4096
```

### 7.4 Conventions de naming

- **Modules** : `snake_case.axle` (`hash_map.axle` pas `hashmap.axle`).
- **Classes** : `PascalCase` (`HashMap`, `StringBuilder`).
- **Méthodes** : `camelCase` (`put`, `removeAt`, `containsKey`).
- **Const globaux** : `SCREAMING_SNAKE_CASE` (`HMAP_INITIAL_CAP`).
- **Helpers privés (intra-module)** : préfixe `_` (`_grow`, `_findSlot`).
- **Intrinsics codegen** : préfixe `__` + suffixe explicite (`__hash_of`, `__bucket_sizeof`).
- **FFI direct libc** : préfixe `__libc_` quand exposé hors `ffi/libc/` ; tel quel dans
  `ffi/libc/`.
- **FFI direct LLVM** : préfixe `__intr_` (`__intr_ctpop_i32`).
- **Méthodes throwing** : nommer normalement (`get` throws), pas de suffixe.
- **Méthodes non-throwing alternatives** : suffixe `Or` (`getOrDefault`, `getOrNull`).

### 7.5 Politique de breaking changes (versionnage stdlib)

Le `stdlib_meta.bin` a déjà `CURRENT_SCHEMA_VERSION = 1`. La migration :

- **Bumpe en V2** quand on introduit `HirTypeRef::Ptr` et `HirTypeRef::Slice`.
- **Bumpe en V3** quand on ajoute `link_name_override : Option<String>` à `HirFunctionExport`.
- **Bumpe en V4** quand on retire `AxleString` du marshal (Phase 5+).

Chaque bumpe :
1. `axle.exe` refuse les blobs d'une version antérieure (déjà le comportement existant).
2. Documenté dans `axle_hir::stdlib_metadata::CURRENT_SCHEMA_VERSION` avec note de migration.
3. Tests `tests/sema/stdlib_meta_compat.rs` vérifient l'incompatibilité.

**Pas de retro-compat user-side** : la migration est interne au compilateur. Le user ne voit
que des APIs `.axle` stables (mêmes noms de classes, mêmes signatures de méthodes, mêmes
exceptions levées). Au niveau ABI binaire, les programmes user-compilés doivent être recompilés
contre la nouvelle stdlib — c'est OK, le compilateur Axle ne garantit pas la stabilité binaire
inter-version aujourd'hui.

### 7.6 Notes sur les tests existants à préserver

Tous les `tests/samples/compile_pass/stdlib/*.axle` doivent continuer à passer pendant
toute la migration. Liste partielle :

- `collections/generic_arraylist.axle` (déjà cité)
- `collections/generic_hashmap.axle`
- `collections/arraylist_clear_reuse.axle`, `arraylist_f64.axle`, etc.
- `text/*.axle` (~30 tests)
- `concurrent/*.axle` (~20 tests)
- `io/*.axle` (~15 tests)

Chaque étape de migration ne supprime un fichier `.rs` qu'**après** que :
1. La version Axle pure passe tous les tests existants pour ce module.
2. Un test de régression compare les outputs du module en mode `--cfg native` vs sans le flag.
3. Le benchmark associé (cf. `.claude/audit/PLAN_BENCHMARK_MULTILANG.md`) ne régresse pas.

---

## §8 Récapitulatif des décisions clés

| # | Décision | Justification |
|---|---|---|
| D1 | `@link_name("malloc") native fn` → résolution directe au symbole linker | Plus court chemin : pas de wrapper Rust intermédiaire |
| D2 | Garde `AxleString` côté FFI pendant migration, introduit `StringView { ptr, len }` Axle-natif en parallèle | Minimise rupture ABI |
| D3 | `hashCode` synthétisé par codegen par mono-dim (pas de trait bounds) | Évite d'introduire un système de bounds générique complet |
| D4 | Hash function : **wyhash** prod, **FNV-1a** test | Débit OK + déterminisme tests |
| D5 | Allocation collections : **heap par défaut**, arena promotion plus tard | Découple migration et escape analysis |
| D6 | Reste natif : runtime + atomics + locks + threads + channels + regex | Définit la frontière "OS / sync primitives / external crate" |
| D7 | Migration ordre : facile → difficile ; A-grade puis B puis C | Valide pipeline avant complexité |
| D8 | Conserver tests existants tels quels comme oracle d'équivalence | Pas de régression observable |
| D9 | `unsafe { }` block requis pour pointer arith ; sema strict hors | Sécurité par défaut |
| D10 | Pas de feature langage ajoutée hors strict nécessaire | Hygiène |

---

## §9 Quick metrics — gain final estimé

Si la migration est complète à la fin de Phase 5 :

| Indicateur | Avant | Après | Δ |
|---|---|---|---|
| LoC Rust natif stdlib | 10 450 | **~2 800** | **−7 650** |
| LoC Axle stdlib | 1 886 | **~7 500** | +5 600 |
| Nombre de `#[axle_native]` exports | 630 | **~150** | −480 |
| Fichiers `native/*.rs` | 45 | **~10** | −35 |
| FFI calls dans hot path HashMap.put | 1 par op | **0** (inliné) | −1 |
| Visibilité LLVM cross-language | nulle | totale | qualitatif |
| Empreinte runtime (libaxle_runtime.a) | ~1.2 MB | **~600 KB** | −50 % |

**Gain perf attendu** (extrapolation conservative basée sur §1.2) :
- HashMap.put/get : **2-3×** sur petites clés
- ArrayList.get : **10-20×** dans une boucle chaude (inlining + bounds-check hoisting)
- String ops : **1.5-2×** (suppression strlen + transfer d'AxleString)
- Net IO : **inchangé** (syscall dominant)
- Math transcendantes : **inchangé** (libm dominant)

**Mais** le vrai gain qualitatif est :
- Escape analysis voit les collections → arena promotion possible
- arena_reset() libère les buckets HashMap d'une boucle locale
- Spécialisation par site (HashMap toujours avec clé 16-bytes → LLVM la spécialise)
- Lisibilité : 7 500 LoC d'Axle vs 10 450 LoC de Rust + macros `paste!` opaques
- Maintenabilité : la stdlib redevient un projet *Axle*, pas un projet *Rust qui expose Axle*.

---

**Fin du document.**
