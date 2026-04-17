# AUDIT STDLIB — PRÉCOMPILATION, VALIDATION AU BUILD, FFI ROBUSTE

> **Objet** : refonte complète de la chaîne `axle_stdlib` — de l'écriture d'une
> `native fn` jusqu'à son appel depuis un programme user compilé.
>
> **Problème actuel en une phrase** : la stdlib est aujourd'hui une paire
> `.axle`/`.rs` dont la cohérence n'est jamais vérifiée, dont les signatures
> sont ignorées par le codegen (toutes déclarées `(ptr, ptr) -> ptr`), dont les
> impls Rust n'exposent **aucun symbole FFI**, et qui est re-lexée/re-parsée à
> chaque compilation user. Résultat : si un user ose appeler
> `file.readAll()`, le binaire produit a des symboles non-résolus au linking,
> ou crashe au runtime.
>
> **Solution en une phrase** : la stdlib devient un **artefact précompilé**
> embarqué dans `axle.exe`, dont la validité (cohérence `.axle` ↔ `.rs`,
> signatures, typecheck) est garantie par le build de `axle_stdlib` lui-même.
> Si `axle.exe` est buildé, sa stdlib est fonctionnelle **par construction**.

---

## TABLE DES MATIÈRES

1. [Diagnostic de l'état actuel](#1-diagnostic-de-létat-actuel)
2. [Principes directeurs](#2-principes-directeurs)
3. [Architecture cible — vue d'ensemble](#3-architecture-cible--vue-densemble)
4. [Structure du crate `axle_stdlib` refondu](#4-structure-du-crate-axle_stdlib-refondu)
5. [Build pipeline de la stdlib (6 étapes)](#5-build-pipeline-de-la-stdlib-6-étapes)
6. [Format des artefacts précompilés](#6-format-des-artefacts-précompilés)
7. [Convention de nommage FFI](#7-convention-de-nommage-ffi)
8. [Marshalling des types et des exceptions](#8-marshalling-des-types-et-des-exceptions)
9. [Le prélude — les 3 classes de builtins](#9-le-prélude--les-3-classes-de-builtins)
10. [Fin du hardcoding dans sema/codegen](#10-fin-du-hardcoding-dans-semacodegen)
11. [Linking du bitcode Axle stdlib](#11-linking-du-bitcode-axle-stdlib)
12. [Enforcement de `Visibility::Private`](#12-enforcement-de-visibilityprivate)
13. [Keywords réservés et shadowing](#13-keywords-réservés-et-shadowing)
14. [Vraies signatures FFI en codegen](#14-vraies-signatures-ffi-en-codegen)
15. [Workflow DX — ajouter une fonction stdlib](#15-workflow-dx--ajouter-une-fonction-stdlib)
16. [Plan de migration incrémental](#16-plan-de-migration-incrémental)
17. [Annexes](#17-annexes)

---

## 1. Diagnostic de l'état actuel

### 1.1. Les 6 faits vérifiés

Audit effectué ligne par ligne dans :
- `crates/axle_stdlib/src/{io,collections,concurrent,net}.{axle,rs}`
- `crates/axle_stdlib/src/lib.rs`
- `crates/axle_stdlib/Cargo.toml`
- `crates/axle_sema/src/stdlib_loader.rs`
- `crates/axle_sema/src/analyzer/imports.rs`
- `crates/axle_codegen/src/runtime/stdlib_ffi.rs`
- `crates/axle_codegen/src/emit/mod.rs`
- `crates/axle_codegen/build.rs`
- `crates/axle_common/src/stdlib.rs`

Les 6 faits :

**F1 — Structure à deux fichiers par module**

Chaque module stdlib est une paire :

```
crates/axle_stdlib/src/
├── io.axle           ← signatures Axle (classes, methods native, factory fn)
├── io.rs             ← impl Rust (Arc<Mutex<...>>, fs, io)
├── collections.axle
├── collections.rs
├── concurrent.axle
├── concurrent.rs
├── net.axle
├── net.rs
├── errors.rs         ← seulement Rust
└── lib.rs            ← module root
```

**F2 — Les impls Rust n'exposent AUCUN symbole FFI**

```bash
$ grep -rn "no_mangle\|extern \"C\"" crates/axle_stdlib/src/*.rs
(aucun résultat)
```

Comparaison : `axle_runtime/src/ffi.rs` expose `__axle_exit`, `__axle_sleep`,
`__axle_now`, `axle_printf_s`, `axle_string_concat`, etc. — tous
`#[no_mangle] pub extern "C" fn`. Mais `axle_stdlib` ne fait que du Rust
générique avec `Arc<Mutex<T>>` et `impl<T: Clone>`. **Ces 1086 lignes de Rust
ne sont utilisables par personne** — pas linkables depuis un binaire Axle,
pas exportées, mortes.

**F3 — Le codegen déclare des externs bidon**

`crates/axle_codegen/src/runtime/stdlib_ffi.rs:58-67` :

```rust
// For now, use a generic signature: (ptr, ptr) -> ptr
// The actual marshalling happens at the Axle→Rust boundary
let fn_type = ptr_type.fn_type(
    &[
        BasicMetadataTypeEnum::PointerType(ptr_type),
        BasicMetadataTypeEnum::PointerType(ptr_type),
    ],
    false, // Not variadic
);
let fn_value = module.add_function(&ffi_name, fn_type, None);
```

**Toutes** les fonctions stdlib sont déclarées `(ptr, ptr) -> ptr`
indépendamment de leur vraie signature. Le commentaire "The actual
marshalling happens at the Axle→Rust boundary" est mensonger : aucun
marshalling n'existe. Si user appelle `file.length() : i64`, le code LLVM
récupère un `ptr` et le traite comme un `i64` — comportement indéfini.

**F4 — Le préfixe `__axle_stdlib_` n'existe nulle part côté Rust**

```bash
$ grep -l "__axle_stdlib" crates/ -r
crates/axle_codegen/src/runtime/stdlib_ffi.rs      ← déclare les externs
crates/axle_codegen/src/runtime/README.md          ← doc
crates/axle_codegen/src/ir/README.md               ← doc
```

Le codegen **déclare** des externs `__axle_stdlib_io_readAll`, mais
**personne ne les définit**. Au linking (`lld`), ces symboles sont
non-résolus. Soit `lld` produit un warning et place des stubs qui crashent
au runtime, soit il échoue avec `undefined reference`.

**F5 — Le sema re-parse les `.axle` à chaque compilation**

`crates/axle_sema/src/stdlib_loader.rs:46-68` :

```rust
pub fn load_module(&mut self, source: &str) -> Result<&Program, StdlibLoadError> {
    if self.cache.contains_key(source) { return Ok(&self.cache[source]); }
    let path = self.resolve_path(source);
    let source_code = std::fs::read_to_string(&path)...;  // I/O disque
    let tokens = axle_lexer::tokenize(&source_code)...;   // re-tokenize
    let program = axle_parser::parse(tokens)...;          // re-parse
    self.cache.insert(source.to_string(), program);
    Ok(&self.cache[source])
}
```

Fait **à chaque démarrage du processus `axle`**. `once_cell::Lazy` cache au
niveau du processus mais chaque nouvelle invocation CLI re-paie. Mesure
empirique estimée : 50-200 ms par compilation user, purement gaspillés.

**F6 — Les tests passent par accident**

```rust
#[test]
fn test_import_multiple_modules() {
    let result = analyze_code(
        "import { println } from \"std/io\"; \
         import { exit } from \"std/system\"; \       ← n'existe pas
         fn main() : void { println(\"test\"); exit(0); }"
    );
    assert!(result.is_ok());
}
```

`"std/system"` n'est dans ni `STDLIB_MODULES` ni le filesystem. Le
`collect_stdlib_import` logge un warning et **fallback silencieusement en
opaque import** (§imports.rs:151-160). `println` et `exit` sont des
builtins pré-enregistrés par `Analyzer::new()`. **Le test valide que les
builtins sont dans le scope global, pas que les imports stdlib marchent.**

### 1.2. Conséquences observables

**C1 — La stdlib actuelle est théoriquement inutilisable.** Si user écrit :

```axle
import { File } from "std/io";
fn main() : void {
    let f : File = fileNew("data.txt");
    let content : string = f.readAll();
    println(content);
}
```

La compilation sema passe (la metadata de `io.axle` est chargée). Le codegen
produit un LLVM IR avec un extern `__axle_stdlib_io_readAll` déclaré
`(ptr, ptr) -> ptr`. Le linker échoue (`undefined reference to
__axle_stdlib_io_readAll`). **Aucun programme user réaliste ne compile avec
un vrai usage de la stdlib.**

**C2 — `println` marche, mais pour la mauvaise raison.**
`println` n'est pas résolu via `"std/io"`, il est résolu via
`register_builtins()` qui l'injecte dans la scope globale avec un symbole
câblé au runtime (pas au stdlib). L'illusion que "la stdlib marche" vient
uniquement de ce court-circuit.

**C3 — La validation "au build" est absente.** `cargo build -p axle_stdlib`
compile les `.rs` (Rust seul) et ne touche pas aux `.axle`. Les `.axle`
sont lus **à chaque compilation user**, moment où il est trop tard pour
émettre des erreurs claires à l'auteur de la stdlib. **Un bug dans
`io.axle` ne sera découvert qu'à la première invocation user sur cet
import.**

**C4 — Hardcoding dispersé dans les couches compilateur.**

`axle_common/src/stdlib.rs:5` :
```rust
pub const STDLIB_MODULES: &[&str] = &["std/io", "std/concurrent", "std/collections", "std/net"];
```

`axle_sema/src/analyzer/imports.rs:91-99` :
```rust
fn is_known_builtin(name: &str) -> bool {
    matches!(name, fn_name::PRINT | fn_name::PRINTLN | fn_name::EXIT
                 | fn_name::SLEEP | fn_name::NOW)
}
```

`axle_sema/src/analyzer/builtins.rs` : enregistrement codé en dur dans un
fichier dédié.

`axle_codegen/src/ir/expressions.rs:278` :
```rust
if name == labels::BUILTIN_PRINT || name == labels::BUILTIN_PRINTLN {
    return self.codegen_print_builtin(name, args);
}
```

Trois (!) endroits où la liste des builtins est codée en dur, chacun en
divergence possible.

**C5 — `Visibility::Private` est parsé mais jamais enforced.**

```bash
$ grep -rn "Visibility::Private\|\.visibility\b" crates/axle_sema/ crates/axle_codegen/
(aucun résultat)
```

Donc aujourd'hui si une classe stdlib expose un champ `private inner : i32`,
le user peut écrire `br.inner = 42` et corrompre le handle runtime. Pas de
crash du compilateur — un segfault du binaire produit.

### 1.3. Résumé du diagnostic

| Aspect                              | État actuel                      | Conséquence                                      |
|-------------------------------------|----------------------------------|--------------------------------------------------|
| Cohérence `.axle` ↔ `.rs`          | Aucune vérification             | Divergence silencieuse                           |
| Export FFI des `.rs`               | Aucun `extern "C"`              | Symboles non-résolus au linking                  |
| Signatures FFI côté codegen         | Toutes `(ptr, ptr) -> ptr`      | ABI incorrect, UB au runtime                     |
| Re-parsing des `.axle`              | À chaque compilation user       | 50-200 ms gaspillés par invocation               |
| Validation des `.axle`              | Au runtime user, pas au build   | Erreurs chez l'utilisateur, pas chez l'auteur    |
| Catalogue stdlib                    | Hardcodé dans 3 fichiers        | Désynchronisation certaine                       |
| Builtins (`println`, etc.)          | Court-circuit dans `Analyzer`   | Le "contrat stdlib" n'est pas respecté           |
| `Visibility::Private`               | Parsé, ignoré                   | Handles runtime accessibles en écriture au user  |
| Tests                               | Passent par accident            | Aucune garantie                                  |

**Conclusion** : la stdlib actuelle est **décorative**. Elle compile, elle
test, elle n'est utilisable qu'à travers les quelques builtins câblés en
dur. Tout le travail fait dans `.axle` et dans les impls Rust génériques
(1086 lignes) est mort.

---

## 2. Principes directeurs

Les 6 principes qui gouvernent la refonte. Chaque décision de design doit
pouvoir être justifiée par au moins l'un d'eux.

### P1 — La stdlib est un artefact compilé, embarqué dans `axle.exe`

Après le build de `axle.exe`, **le binaire est autonome**. Il n'y a :

- Pas d'`AXLE_STDLIB_DIR` à configurer.
- Pas de fallback `PathBuf::from("crates/axle_stdlib/src")`.
- Pas de lecture disque pour charger un `io.axle`.
- Pas de re-lex, pas de re-parse, pas de re-typecheck de la stdlib.

`axle.exe` contient **trois** artefacts stdlib embarqués via `include_bytes!` :

```
axle.exe
├── (binaire du compilateur)
└── embedded:
    ├── STDLIB_META  (metadata sémantique désérialisable)
    ├── STDLIB_BC    (LLVM bitcode des fonctions non-native)
    └── STDLIB_LIB   (static archive Rust, extraite au moment du linking)
```

### P2 — La cohérence est une propriété du build de la stdlib

Le build de `axle_stdlib` **échoue** si :

- Une méthode `native fn` déclarée dans un `.axle` n'a pas d'implémentation
  `pub extern "C"` correspondante dans le `.rs` frère.
- Un symbole FFI Rust avec le préfixe `__axle_stdlib_*` n'est référencé par
  aucun `.axle`.
- Une signature Axle et sa signature Rust sont incompatibles (types non
  marshallables, arité différente).
- Un `.axle` a une erreur de lex / parse / typecheck / Visibility.
- Une fonction non-`native` d'un `.axle` a un corps qui ne compile pas en
  bitcode LLVM.

Si `cargo build -p axle_stdlib` réussit, **la stdlib est 100 % fonctionnelle
par construction**. Aucun programme user n'aura jamais d'erreur liée à la
stdlib elle-même (seulement à son propre usage).

### P3 — Mixte Rust + Axle, avec rôles distincts

Chaque module stdlib a deux parties :

- **Partie basse (Rust)** : les `native fn` — appels système, libc, I/O,
  concurrence au niveau thread, memory arena. Compilées en static archive,
  exposées en `extern "C"`.

- **Partie haute (Axle)** : les fonctions normales (sans `native`) —
  factories (`fileNew`), logique de glue (`fn readLines(f: File) -> ...
  { f.readAll().split('\n') }`), méthodes qui composent plusieurs `native
  fn`. Compilées en LLVM bitcode au build de la stdlib.

Les deux sont **stockées côte à côte** dans l'artefact final, et linkées
ensemble dans chaque binaire user.

### P4 — Le "builtin" est une propriété de prélude, pas de hardcode

Il n'y a **pas** de concept "builtin" spécial dans le compilateur. Il y a :

- Un **prélude** : un ensemble de fonctions stdlib auto-importées dans
  chaque fichier Axle. Contenu défini par la metadata stdlib, pas par le
  code compilateur.

- Des **fonctions internes** : des `native fn` stdlib préfixées `__` que le
  compilateur émet pour lowering des syntaxes spéciales (`spawn`, `await`,
  `async`). Jamais appelables directement par le user, réservées au
  compilateur.

Conséquence : `println` n'est pas mentionné dans `axle_sema/src/analyzer/
builtins.rs` (fichier qui disparaît). Il est découvert via la metadata
stdlib, exactement comme `File` ou `ArrayList`.

### P5 — Zéro hardcoding du catalogue stdlib

Après refonte, les éléments suivants sont **générés** par le build de la
stdlib, pas maintenus à la main :

- Liste des modules (`std/io`, `std/concurrent`, ...) : déduite du
  filesystem du crate `axle_stdlib` au build.
- Symboles du prélude : annotés dans les `.axle` eux-mêmes.
- Mapping nom-Axle → symbole-FFI : généré par le mangling automatique
  (§7).
- Signatures LLVM des externs : calculées à partir des signatures Axle (§14).

Tous ces éléments vivent dans un unique artefact `stdlib_meta.bin`, lu par
sema/codegen.

### P6 — `axle.exe` est la source de vérité

Pour le développeur user (qui compile avec `axle`), la stdlib est ce que
son `axle.exe` dit qu'elle est. Pas de version mismatch possible : le
compilateur et sa stdlib sont **la même livraison**, builds ensemble, testés
ensemble.

---

## 3. Architecture cible — vue d'ensemble

```
╔══════════════════════════════════════════════════════════════════════╗
║  PHASE 1 : BUILD DE axle_stdlib  (cargo build -p axle_stdlib)        ║
╠══════════════════════════════════════════════════════════════════════╣
║                                                                      ║
║   ┌──────────────────┐         ┌──────────────────┐                  ║
║   │  axle/io.axle    │         │  native/io.rs    │                  ║
║   │  (signatures     │         │  (impl Rust      │                  ║
║   │   + glue Axle)   │         │   #[no_mangle]   │                  ║
║   └────────┬─────────┘         └────────┬─────────┘                  ║
║            │                            │                            ║
║            │  build.rs orchestre:       │                            ║
║            │                            │                            ║
║            ▼                            ▼                            ║
║   ┌─────────────────┐          ┌─────────────────┐                   ║
║   │  axle_frontend  │          │  rustc          │                   ║
║   │  lex+parse      │          │  .rs -> .o      │                   ║
║   └────────┬────────┘          └────────┬────────┘                   ║
║            │ AstProgram                 │ object files               ║
║            ▼                            │                            ║
║   ┌─────────────────┐                   │                            ║
║   │  axle_sema      │                   │                            ║
║   │  AST -> HIR     │                   │                            ║
║   │  + typecheck    │                   │                            ║
║   └────────┬────────┘                   │                            ║
║            │ HirProgram                 │                            ║
║            │                            │                            ║
║            ▼                            ▼                            ║
║   ┌────────────────────────────────────────────┐                     ║
║   │  stdlib-validator (NEW)                    │                     ║
║   │  - parse signatures `native fn` Axle       │                     ║
║   │  - collect `#[axle_native]` Rust exports   │                     ║
║   │  - verify 1:1 match                        │                     ║
║   │  - verify ABI compatibility                │                     ║
║   └────────────────────┬───────────────────────┘                     ║
║                        │  OK / FAIL                                  ║
║                        ▼                                             ║
║   ┌──────────────────────────────────────────┐                       ║
║   │  axle_codegen::compile_stdlib_module     │                       ║
║   │  (compiles non-native fn to bitcode)     │                       ║
║   └──────────┬───────────────────────────────┘                       ║
║              │                                                       ║
║              ▼                                                       ║
║   ┌──────────────────────────────────────────────────────┐           ║
║   │  ARTIFACTS (target/axle_stdlib_compiled/):           │           ║
║   │   ├─ stdlib.bc       ← bitcode LLVM (fn non-native)  │           ║
║   │   ├─ stdlib_meta.bin ← HIR sérialisé + table FFI     │           ║
║   │   └─ libaxle_stdlib.a ← static archive Rust          │           ║
║   └──────────────────────────────────────────────────────┘           ║
║                                                                      ║
╚══════════════════════════════════════════════════════════════════════╝

                              │
                              │ build.rs de axle_cli embarque ces 3 fichiers
                              │ via include_bytes! dans le binaire axle.exe
                              │
                              ▼

╔══════════════════════════════════════════════════════════════════════╗
║  PHASE 2 : BUILD DE axle.exe  (cargo build -p axle_cli)              ║
╠══════════════════════════════════════════════════════════════════════╣
║                                                                      ║
║   axle_cli/build.rs :                                                ║
║     - lit target/axle_stdlib_compiled/stdlib.bc                      ║
║     - lit target/axle_stdlib_compiled/stdlib_meta.bin                ║
║     - lit target/axle_stdlib_compiled/libaxle_stdlib.a               ║
║     - produit des `const ... : &[u8] = include_bytes!(...)`          ║
║                                                                      ║
║   axle.exe final :                                                   ║
║     = binaire compilateur + 3 blobs embarqués                        ║
║                                                                      ║
╚══════════════════════════════════════════════════════════════════════╝

                              │
                              │ user : axle build main.axle
                              ▼

╔══════════════════════════════════════════════════════════════════════╗
║  PHASE 3 : COMPILATION D'UN PROGRAMME USER                           ║
╠══════════════════════════════════════════════════════════════════════╣
║                                                                      ║
║   axle_cli::main() :                                                 ║
║     1. Désérialise STDLIB_META (1 fois par process, via OnceLock)    ║
║     2. Injecte le prélude dans la scope globale sema                 ║
║     3. Parse main.axle + dépendances user                            ║
║     4. sema:  `import { X } from "std/io"` -> consulte la metadata   ║
║     5. codegen: pour chaque call à `File.readAll` -> mangling auto   ║
║              -> declare `__axle_stdlib_io_File_readAll`              ║
║              avec la VRAIE signature (depuis metadata)               ║
║     6. codegen: produit main.bc                                      ║
║     7. Linker (lld):                                                 ║
║          extract libaxle_stdlib.a dans /tmp                          ║
║          write STDLIB_BC dans /tmp/stdlib.bc                         ║
║          llvm-link main.bc + stdlib.bc -> final.bc                   ║
║          llc + lld avec libaxle_stdlib.a                             ║
║     8. Binaire user produit                                          ║
║                                                                      ║
║   Tous les symboles résolvent.                                       ║
║   Zéro I/O sur les .axle.                                            ║
║   Zéro re-parsing.                                                   ║
║                                                                      ║
╚══════════════════════════════════════════════════════════════════════╝
```

---

## 4. Structure du crate `axle_stdlib` refondu

### 4.1. Arborescence actuelle (à remplacer)

```
crates/axle_stdlib/
├── Cargo.toml
└── src/
    ├── lib.rs
    ├── io.axle       ← mêlés
    ├── io.rs
    ├── collections.axle
    ├── collections.rs
    ├── concurrent.axle
    ├── concurrent.rs
    ├── net.axle
    ├── net.rs
    └── errors.rs
```

### 4.2. Arborescence cible

```
crates/axle_stdlib/
├── Cargo.toml
├── build.rs                        ← ORCHESTRE tout le build
│
├── axle/                           ← la partie Axle (signatures + glue)
│   ├── prelude.toml                ← liste des fn du prélude + leur module
│   ├── io.axle
│   ├── collections.axle
│   ├── concurrent.axle
│   ├── net.axle
│   └── system.axle                 ← NOUVEAU : exit, sleep, now, env
│
├── native/                         ← la partie Rust (impl FFI)
│   ├── mod.rs                      ← déclare les sous-modules
│   ├── io.rs
│   ├── collections.rs
│   ├── concurrent.rs
│   ├── net.rs
│   ├── system.rs                   ← NOUVEAU
│   ├── marshal.rs                  ← types AxleString, AxleException, etc.
│   └── errors.rs
│
└── src/
    └── lib.rs                      ← public re-exports pour tests
```

**Séparation claire** :
- Les `.axle` sont **uniquement** dans `axle/`.
- Les `.rs` sont **uniquement** dans `native/`.
- Le `build.rs` est le seul point d'orchestration.

### 4.3. Contenu de `axle/prelude.toml`

Le prélude est déclaré explicitement, pas inféré. Format TOML parce qu'il est
édité à la main et lu par `build.rs` sans dépendance sur le compilateur Axle :

```toml
# Fonctions auto-importées dans chaque fichier Axle.
# Schéma : "nom_fonction" = "chemin_module"

[free_functions]
print    = "std/io"
println  = "std/io"
exit     = "std/system"
sleep    = "std/system"
now      = "std/system"

# Types auto-référençables (pas besoin d'importer pour utiliser leur nom).
# Leurs méthodes ne sont PAS auto-importées, il faut `let s : String = ...`.
[types]
String       = "std/io"       # type fondamental
Array        = "std/collections"
ArrayList    = "std/collections"
HashMap      = "std/collections"
HashSet      = "std/collections"
Future       = "std/concurrent"
AsyncFuture  = "std/concurrent"

# Fonctions internes (préfixe __) appelées par le lowering du compilateur.
# NE sont PAS dans le prélude user-visible — mais sont auto-disponibles
# pour les passes de lowering de sema/codegen.
[internal]
"__spawn_task"          = "std/concurrent"    # lowering de `spawn expr`
"__await_future"        = "std/concurrent"    # lowering de `await expr`
"__make_async_future"   = "std/concurrent"    # lowering de `async { ... }`
"__string_concat"       = "std/io"            # lowering de `str1 + str2`
"__array_index_get"     = "std/collections"   # lowering de `arr[i]`
"__array_index_set"     = "std/collections"   # lowering de `arr[i] = v`
```

### 4.4. Contenu typique de `axle/io.axle` (refondu)

```axle
// std/io — stream abstractions, printing, file handles.

// === Exceptions (Classe 3 de la spec : definied en Axle, throwable partout) ===
class IOException {
    message : string,
    fn getMessage() : string { return this.message; }
}
class FileNotFoundException {
    path : string,
    fn getMessage() : string { return "File not found: " + this.path; }
}

// === Classes opaques (handles vers Rust runtime) ===
class File {
    // Champs privés : enforced par le sema (cf. §12). User code peut pas
    // écrire f.path = "..." depuis un autre module.
    private path : string,

    native fn exists() : boolean;
    native fn length() : i64 throws IOException;
    native fn delete() : void throws IOException;
    native fn readAll() : string throws IOException;
    native fn writeAll(content : string) : void throws IOException;
}

class BufferedReader {
    // Handle runtime : opaque côté user, manipulé par les native fn.
    private inner : i64,
    native fn readLine() : string throws IOException;
    native fn readAll() : string throws IOException;
    native fn close() : void throws IOException;
}

// === Fonctions libres natives ===
// Ces fonctions sont les builtins du prélude.
native fn print(s : string) : void;
native fn println(s : string) : void;

// === Factories (fonctions Axle normales — compilées en bitcode) ===
fn fileNew(path : string) : File {
    let f : File = new File();
    f.path = path;     // OK : on est dans le même module std/io
    return f;
}

// === Internes (compilateur uniquement) ===
native fn __string_concat(a : string, b : string) : string;
```

### 4.5. Contenu typique de `native/io.rs` (refondu)

```rust
// std/io native implementations.
//
// Conventions :
// - Fonction Axle `std/io::File.readAll` → symbole Rust
//   `__axle_stdlib_io_File_readAll`.
// - Toute fonction qui peut throw a un paramètre `err: *mut AxleException`
//   et retourne `bool` (true = OK, false = exception).
// - Les types Axle sont marshallés via `crate::native::marshal`.

use crate::native::marshal::{AxleString, AxleException};
use std::fs;
use std::path::PathBuf;

// === Types opaques ===
// Jamais instanciés directement : le handle côté Axle est un i64 qui
// indexe dans cette table (registre runtime).
#[repr(C)]
pub struct File {
    path: [u8; 256],  // C-compatible layout
}

// === Native functions ===

#[no_mangle]
pub extern "C" fn __axle_stdlib_io_File_exists(
    self_ptr: *const File,
) -> bool {
    let file = unsafe { &*self_ptr };
    PathBuf::from(file.path_str()).exists()
}

#[no_mangle]
pub extern "C" fn __axle_stdlib_io_File_readAll(
    self_ptr: *const File,
    out:      *mut AxleString,
    err:      *mut AxleException,
) -> bool {
    let file = unsafe { &*self_ptr };
    match fs::read_to_string(file.path_str()) {
        Ok(content) => {
            unsafe { *out = AxleString::from_rust(content); }
            true
        }
        Err(e) => {
            unsafe {
                *err = AxleException::io_exception(&e.to_string());
            }
            false
        }
    }
}

#[no_mangle]
pub extern "C" fn __axle_stdlib_io_print(s: AxleString) {
    print!("{}", s.as_str());
}

#[no_mangle]
pub extern "C" fn __axle_stdlib_io_println(s: AxleString) {
    println!("{}", s.as_str());
}

#[no_mangle]
pub extern "C" fn __axle_stdlib_io___string_concat(
    a: AxleString,
    b: AxleString,
) -> AxleString {
    let mut s = String::with_capacity(a.len() + b.len());
    s.push_str(a.as_str());
    s.push_str(b.as_str());
    AxleString::from_rust(s)
}

// (… autres méthodes …)

impl File {
    fn path_str(&self) -> &str {
        let end = self.path.iter().position(|&b| b == 0).unwrap_or(256);
        std::str::from_utf8(&self.path[..end]).unwrap_or("")
    }
}
```

### 4.6. Cargo.toml cible

```toml
[package]
name = "axle_stdlib"
version.workspace = true
edition = "2021"

[lib]
# staticlib : produit libaxle_stdlib.a pour linking avec binaires user.
# rlib     : pour les tests Rust internes et dev-deps.
crate-type = ["staticlib", "rlib"]

[dependencies]
axle_runtime = { path = "../axle_runtime" }
parking_lot  = "0.12"
thiserror    = "1"

# Build-time : doit pouvoir invoquer axle_frontend + sema + codegen pour
# compiler les .axle en bitcode.
[build-dependencies]
axle_lexer    = { path = "../axle_lexer" }
axle_parser   = { path = "../axle_parser" }
axle_ast      = { path = "../axle_ast" }
axle_sema     = { path = "../axle_sema" }
axle_codegen  = { path = "../axle_codegen" }
axle_common   = { path = "../axle_common" }
axle_hir      = { path = "../axle_hir" }   # (une fois créé, §1er rapport)
syn           = { version = "2", features = ["full"] }
quote         = "1"
toml          = "0.8"
bincode       = "1"
serde         = { version = "1", features = ["derive"] }

[dev-dependencies]
# Pour vérifier les artefacts au runtime des tests du crate.
```

**Décision de design** : `axle_stdlib` devient un crate **avec `build.rs`
qui orchestre toute la chaîne compilateur**. Le `build.rs` importe
`axle_sema` et `axle_codegen` comme `build-dependencies` pour faire tourner
lex/parse/typecheck/codegen sur les `.axle`. C'est lourd mais c'est
exactement ce qu'il faut pour **shift-left la validation**.


---

## 5. Build pipeline de la stdlib (6 étapes)

Le `build.rs` de `axle_stdlib` implémente la séquence suivante. Chaque étape
a une fonction principale bien nommée, chacune testable. L'échec de
n'importe quelle étape échoue `cargo build -p axle_stdlib` avec un message
clair.

### 5.1. Étape 1 — Enumerate modules

```rust
// build.rs
fn enumerate_stdlib_modules() -> Vec<StdlibModuleSource> {
    let axle_dir = manifest_dir().join("axle");
    let native_dir = manifest_dir().join("native");

    let mut modules = Vec::new();
    for entry in std::fs::read_dir(&axle_dir).expect("read axle/ dir") {
        let path = entry.unwrap().path();
        if path.extension().map(|e| e == "axle").unwrap_or(false) {
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            let axle_file = path;
            let native_file = native_dir.join(format!("{}.rs", name));

            modules.push(StdlibModuleSource {
                module_path: format!("std/{}", name),
                axle_file,
                native_file: native_file.exists().then_some(native_file),
            });
        }
    }
    modules.sort_by(|a, b| a.module_path.cmp(&b.module_path));
    modules
}

struct StdlibModuleSource {
    module_path: String,        // "std/io"
    axle_file: PathBuf,         // axle/io.axle
    native_file: Option<PathBuf>, // native/io.rs (peut être absent)
}
```

**Invariant** : la liste des modules est déduite du filesystem, pas codée
en dur. Ajouter un fichier `axle/foo.axle` suffit pour exposer `std/foo`
après rebuild.

### 5.2. Étape 2 — Parse & typecheck each `.axle`

```rust
fn parse_and_typecheck_module(
    source: &StdlibModuleSource,
) -> Result<HirModule, BuildError> {
    let text = fs::read_to_string(&source.axle_file)?;
    let tokens = axle_lexer::tokenize(&text)
        .map_err(|e| BuildError::lex(&source.axle_file, e))?;
    let ast = axle_parser::parse(tokens)
        .map_err(|e| BuildError::parse(&source.axle_file, e))?;
    let hir = axle_sema::analyze_module(ast, ModuleContext::stdlib(&source.module_path))
        .map_err(|e| BuildError::sema(&source.axle_file, e))?;
    Ok(hir)
}
```

La variante `ModuleContext::stdlib(path)` indique au sema :

- Le module en cours est le module `path` (pas `main`).
- Les imports entre modules stdlib sont autorisés (`std/io` peut importer
  `std/collections::ArrayList`) et résolus par la metadata déjà construite.
- Pas de `main` requis (un module stdlib n'a pas de point d'entrée).

**Invariant** : aucun `.axle` n'arrive dans la phase suivante sans avoir
été typechecké avec succès.

### 5.3. Étape 3 — Collect Rust `#[axle_native]` annotations

On n'inspecte pas les `.rs` en lisant le code source brut (fragile). On
utilise une macro `#[axle_native]` qui :

1. Marque la fonction comme `#[no_mangle] pub extern "C"`.
2. Émet dans un fichier manifeste (généré par build.rs via `cargo:rustc-env`)
   une entrée `module::symbol` que le validateur lit.

Macro côté Rust :

```rust
// axle_stdlib_macros/src/lib.rs  (crate proc-macro)
use proc_macro::TokenStream;
use quote::quote;

#[proc_macro_attribute]
pub fn axle_native(_attr: TokenStream, item: TokenStream) -> TokenStream {
    let func: syn::ItemFn = syn::parse_macro_input!(item);
    let name = &func.sig.ident;
    // Émet la fonction avec #[no_mangle] pub extern "C"
    let expanded = quote! {
        #[no_mangle]
        pub extern "C" #func
    };
    // Note : la collecte du manifeste se fait via un autre mécanisme
    // (voir §5.4) qui scanne les attributs au build time, pas à la
    // compile-time de la macro.
    expanded.into()
}
```

Usage côté impl :

```rust
// native/io.rs
use axle_stdlib_macros::axle_native;

#[axle_native]
fn __axle_stdlib_io_File_readAll(
    self_ptr: *const File,
    out: *mut AxleString,
    err: *mut AxleException,
) -> bool { /* impl */ }
```

### 5.4. Étape 4 — Collect native symbols via syn

Le `build.rs` parse les `.rs` côté `native/` avec `syn` pour extraire les
symboles `#[axle_native]` et leurs signatures. C'est **le parser Rust de
la stdlib** — il ne fait pas de type-check, juste de l'extraction
syntaxique :

```rust
fn collect_native_symbols(
    source: &StdlibModuleSource,
) -> Result<Vec<NativeSymbol>, BuildError> {
    let Some(path) = &source.native_file else {
        return Ok(vec![]);
    };
    let text = fs::read_to_string(path)?;
    let file: syn::File = syn::parse_str(&text)
        .map_err(|e| BuildError::rust_parse(path, e))?;

    let mut symbols = Vec::new();
    for item in &file.items {
        if let syn::Item::Fn(func) = item {
            if !has_axle_native_attr(&func.attrs) {
                continue;
            }
            symbols.push(extract_native_symbol(func, path)?);
        }
    }
    Ok(symbols)
}

struct NativeSymbol {
    /// __axle_stdlib_io_File_readAll
    mangled_name: String,
    /// Rust param types, lowered to NativeType (enum simple)
    params: Vec<NativeType>,
    /// Rust return type, lowered to NativeType
    return_type: NativeType,
    /// File + line of the #[axle_native] item
    origin: SourceLocation,
}

enum NativeType {
    Bool, I8, I16, I32, I64, F32, F64,
    PtrConst(Box<NativeType>),
    PtrMut(Box<NativeType>),
    AxleString,
    AxleException,
    UserDefined(String),   // e.g. "File" -> #[repr(C)] struct
}
```

### 5.5. Étape 5 — Validate coherence

Le validateur compare les signatures Axle et Rust, fonction par fonction :

```rust
fn validate_module_coherence(
    hir: &HirModule,
    native_symbols: &[NativeSymbol],
    module_path: &str,
) -> Result<(), BuildError> {
    let axle_natives = collect_axle_native_decls(hir);
    let rust_symbols: HashMap<&str, &NativeSymbol> = native_symbols
        .iter().map(|s| (s.mangled_name.as_str(), s)).collect();

    // Règle 1 : chaque `native fn` Axle a un symbole Rust.
    for (axle_name, axle_sig) in &axle_natives {
        let expected_mangled = mangle_axle_to_ffi(module_path, axle_name, &axle_sig);
        let Some(rust_sym) = rust_symbols.get(expected_mangled.as_str()) else {
            return Err(BuildError::missing_native_impl {
                module: module_path.to_string(),
                axle_name: axle_name.clone(),
                expected_rust_name: expected_mangled,
                axle_decl_location: axle_sig.origin.clone(),
            });
        };
        // Règle 2 : signatures compatibles.
        verify_signature_compatible(axle_sig, rust_sym, module_path, axle_name)?;
    }

    // Règle 3 : chaque symbole Rust __axle_stdlib_* est référencé par un .axle.
    for rust_sym in native_symbols {
        if !is_covered_by_axle(&rust_sym.mangled_name, &axle_natives, module_path) {
            return Err(BuildError::orphan_native_impl {
                rust_name: rust_sym.mangled_name.clone(),
                location: rust_sym.origin.clone(),
            });
        }
    }

    Ok(())
}
```

Messages d'erreur **actionnables** (pas `"Internal error"`), par exemple :

```
error: native function `std/io::File.readAll` is declared in `axle/io.axle`
       but has no Rust implementation.

       Expected Rust symbol: __axle_stdlib_io_File_readAll
       Axle declaration:     axle/io.axle:12
       Checked Rust file:    native/io.rs

       To fix, add to native/io.rs:

       #[axle_native]
       fn __axle_stdlib_io_File_readAll(
           self_ptr: *const File,
           out: *mut AxleString,
           err: *mut AxleException,
       ) -> bool {
           todo!("implement File.readAll")
       }
```

```
error: Rust symbol `__axle_stdlib_io_File_zombie` is exported but no `.axle`
       declares a corresponding native fn.

       Defined at: native/io.rs:88
       Expected in: axle/io.axle

       To fix, either:
       - Add `native fn zombie() : ... ;` in `class File` in `io.axle`, or
       - Remove the `#[axle_native]` attribute from the Rust function
```

### 5.6. Étape 6 — Compile non-native functions to bitcode

Les fonctions Axle normales (sans `native`) sont compilées en LLVM bitcode.
C'est `axle_codegen::compile_stdlib_module` qui fait ça :

```rust
fn compile_non_native_to_bitcode(
    hir_modules: &[HirModule],
    output_path: &Path,
) -> Result<(), BuildError> {
    let context = inkwell::context::Context::create();
    let mut compiler = axle_codegen::Compiler::new("axle_stdlib", &context)
        .with_lto(true);   // compilation LTO-friendly

    for hir in hir_modules {
        compiler.compile_stdlib_module(hir)?;
    }
    // Au lieu de produire un binaire, on écrit le bitcode brut :
    compiler.module().write_bitcode_to_path(output_path)?;
    Ok(())
}
```

Le bitcode produit ne contient **que** les fonctions non-`native`. Les
`native fn` sont référencées comme des `declare` externes — elles seront
résolues au link-time par les symboles du `libaxle_stdlib.a`.

### 5.7. Orchestration finale dans `build.rs`

```rust
fn main() {
    println!("cargo:rerun-if-changed=axle/");
    println!("cargo:rerun-if-changed=native/");
    println!("cargo:rerun-if-changed=prelude.toml");

    match run_build_pipeline() {
        Ok(report) => emit_cargo_metadata(&report),
        Err(e) => {
            eprintln!("\n{}", e.render());
            std::process::exit(1);
        }
    }
}

fn run_build_pipeline() -> Result<BuildReport, BuildError> {
    let modules = enumerate_stdlib_modules();
    let prelude = load_prelude_toml()?;

    let mut hir_modules = Vec::new();
    for source in &modules {
        let hir = parse_and_typecheck_module(source)?;
        let natives = collect_native_symbols(source)?;
        validate_module_coherence(&hir, &natives, &source.module_path)?;
        hir_modules.push(hir);
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let bitcode_path = out_dir.join("stdlib.bc");
    compile_non_native_to_bitcode(&hir_modules, &bitcode_path)?;

    let meta = serialize_metadata(&hir_modules, &prelude)?;
    let meta_path = out_dir.join("stdlib_meta.bin");
    fs::write(&meta_path, &meta)?;

    Ok(BuildReport {
        bitcode_path,
        meta_path,
        modules_compiled: modules.len(),
    })
}
```

---

## 6. Format des artefacts précompilés

Trois artefacts produits, chacun avec un rôle distinct.

### 6.1. `stdlib_meta.bin` — metadata sémantique

**Format** : `bincode` sérialisé de la structure suivante :

```rust
// Dans axle_hir (ou axle_stdlib_meta — crate à décider)
#[derive(Serialize, Deserialize)]
pub struct StdlibMetadata {
    /// Version de l'encodage. Incrémenté à chaque breaking change du schéma.
    pub schema_version: u32,

    /// Toutes les modules stdlib disponibles.
    pub modules: Vec<StdlibModule>,

    /// Le prélude (fonctions auto-importées).
    pub prelude: PreludeSpec,

    /// Table des fonctions internes (préfixe __, lowered par compilateur).
    pub internal_functions: HashMap<InternalRole, QualifiedName>,
}

#[derive(Serialize, Deserialize)]
pub struct StdlibModule {
    /// "std/io"
    pub path: String,

    /// HIR du module (types, fonctions, classes, etc.).
    /// Sema reconstruit la SymbolTable à partir de ça.
    pub hir: HirModuleExport,
}

#[derive(Serialize, Deserialize)]
pub struct HirModuleExport {
    pub types:     Vec<HirTypeExport>,
    pub functions: Vec<HirFunctionExport>,
    pub classes:   Vec<HirClassExport>,
}

#[derive(Serialize, Deserialize)]
pub struct HirFunctionExport {
    pub name:        String,
    pub params:      Vec<HirTypeRef>,
    pub return_type: HirTypeRef,
    pub throws:      Vec<String>,
    pub is_native:   bool,
    pub ffi_symbol:  Option<String>,  // Si is_native : mangled name.
    pub visibility:  Visibility,
}

#[derive(Serialize, Deserialize)]
pub struct PreludeSpec {
    /// nom_fn -> (module_path, ffi_symbol)
    pub free_functions: HashMap<String, QualifiedName>,
    /// nom_type -> module_path
    pub types: HashMap<String, String>,
}

#[derive(Serialize, Deserialize)]
pub struct QualifiedName {
    pub module: String,    // "std/io"
    pub name: String,      // "println"
}

#[derive(Serialize, Deserialize, Hash, Eq, PartialEq)]
pub enum InternalRole {
    SpawnTask,
    AwaitFuture,
    MakeAsyncFuture,
    StringConcat,
    ArrayIndexGet,
    ArrayIndexSet,
    // ...
}
```

**Taille estimée** : quelques dizaines de Ko pour la stdlib actuelle
(~100 fonctions, ~30 types). Embarquer via `include_bytes!` : coût
négligeable sur la taille d'`axle.exe`.

### 6.2. `stdlib.bc` — bitcode LLVM

Sortie brute d'inkwell `Module::write_bitcode_to_path`. Contient :

- Toutes les fonctions Axle **non-native** (factories, glue, logique pure).
- Les `declare` extern pour les fonctions native (leurs vraies signatures
  LLVM, pas `(ptr, ptr) -> ptr`).
- Les types LLVM des classes stdlib (`%"File"`, `%"BufferedReader"`, etc.).

**Taille estimée** : quelques centaines de Ko après LLVM optimization
`-O2`. Embarqué dans `axle.exe` via `include_bytes!`.

### 6.3. `libaxle_stdlib.a` — static archive Rust

Produit par `cargo build --release -p axle_stdlib` en mode `staticlib`.
Contient :

- Toutes les implémentations `#[axle_native] extern "C"`.
- Le runtime Rust (Arc, parking_lot, std::fs, etc.).
- Les dépendances transitives non-FFI nécessaires.

**Taille estimée** : quelques Mo (dépend des deps Rust comme `reqwest`,
`tokio` si utilisées). Stratégie : également embarqué via `include_bytes!`
dans `axle.exe`, extrait dans un `std::env::temp_dir()` au moment du
linking.

Alternative : garder `libaxle_stdlib.a` externe à `axle.exe` et résoudre
par chemin absolu. Moins "single-binary" mais plus léger. **Décision par
défaut : embarqué** pour respecter P1 ("axle.exe est autonome").

### 6.4. Accès depuis `axle.exe`

Dans `axle_cli/build.rs` :

```rust
fn main() {
    // Localise les artefacts produits par le build de axle_stdlib.
    let stdlib_out = workspace_target_dir()
        .join("axle_stdlib_compiled");

    let meta_path = stdlib_out.join("stdlib_meta.bin");
    let bc_path   = stdlib_out.join("stdlib.bc");
    let lib_path  = stdlib_out.join(lib_filename());

    // Vérifie qu'ils existent : sinon erreur claire.
    for path in [&meta_path, &bc_path, &lib_path] {
        if !path.exists() {
            panic!(
                "missing stdlib artifact: {}\n\
                 Run `cargo build -p axle_stdlib` first.",
                path.display()
            );
        }
    }

    println!("cargo:rustc-env=AXLE_STDLIB_META_PATH={}", meta_path.display());
    println!("cargo:rustc-env=AXLE_STDLIB_BC_PATH={}", bc_path.display());
    println!("cargo:rustc-env=AXLE_STDLIB_LIB_PATH={}", lib_path.display());
    println!("cargo:rerun-if-changed={}", meta_path.display());
    println!("cargo:rerun-if-changed={}", bc_path.display());
    println!("cargo:rerun-if-changed={}", lib_path.display());
}
```

Dans `axle_cli/src/stdlib.rs` (nouveau fichier) :

```rust
use std::sync::OnceLock;
use axle_hir::StdlibMetadata;

/// Blobs embarqués dans axle.exe. Lecture zero-cost.
pub(crate) const EMBEDDED_META: &[u8] =
    include_bytes!(env!("AXLE_STDLIB_META_PATH"));

pub(crate) const EMBEDDED_BC: &[u8] =
    include_bytes!(env!("AXLE_STDLIB_BC_PATH"));

pub(crate) const EMBEDDED_LIB: &[u8] =
    include_bytes!(env!("AXLE_STDLIB_LIB_PATH"));

/// Metadata désérialisée. OnceLock : calculée une fois par process.
static METADATA: OnceLock<StdlibMetadata> = OnceLock::new();

pub fn metadata() -> &'static StdlibMetadata {
    METADATA.get_or_init(|| {
        bincode::deserialize(EMBEDDED_META)
            .expect("embedded stdlib metadata corrupted — rebuild axle.exe")
    })
}

/// Extrait libaxle_stdlib.a dans un fichier temporaire pour le linker.
pub fn materialize_static_lib() -> std::io::Result<PathBuf> {
    let temp_dir = std::env::temp_dir().join("axle_stdlib_materialized");
    std::fs::create_dir_all(&temp_dir)?;
    let lib_path = temp_dir.join(lib_filename());
    // Ne ré-écrit que si contenu différent (speed-up compilations successives).
    if should_rewrite(&lib_path, EMBEDDED_LIB)? {
        std::fs::write(&lib_path, EMBEDDED_LIB)?;
    }
    Ok(lib_path)
}

/// Extrait stdlib.bc pour llvm-link.
pub fn materialize_bitcode() -> std::io::Result<PathBuf> {
    let temp_dir = std::env::temp_dir().join("axle_stdlib_materialized");
    std::fs::create_dir_all(&temp_dir)?;
    let bc_path = temp_dir.join("stdlib.bc");
    if should_rewrite(&bc_path, EMBEDDED_BC)? {
        std::fs::write(&bc_path, EMBEDDED_BC)?;
    }
    Ok(bc_path)
}
```

---

## 7. Convention de nommage FFI

**Règle unique et non-négociable** :

```
std/MODULE::SYMBOL_PATH  →  __axle_stdlib_{module_flat}_{symbol_flat}
```

Où :
- `module_flat` : le chemin module après `std/`, avec `/` remplacés par `_`
  et en ASCII minuscule.
- `symbol_flat` : le chemin du symbole dans le module, avec `.` remplacés
  par `_`. **Conserve la casse** (important pour distinguer `File.readAll`
  de `file.readall`).

### 7.1. Cas exhaustifs

| Axle                                    | FFI Rust mangled                                          |
|-----------------------------------------|-----------------------------------------------------------|
| `std/io::println`                        | `__axle_stdlib_io_println`                                |
| `std/io::File.readAll`                   | `__axle_stdlib_io_File_readAll`                           |
| `std/io::BufferedReader.close`           | `__axle_stdlib_io_BufferedReader_close`                   |
| `std/io::__string_concat`                | `__axle_stdlib_io___string_concat`                        |
| `std/collections::ArrayList.add`         | `__axle_stdlib_collections_ArrayList_add`                 |
| `std/net::http.get`                      | `__axle_stdlib_net_http_get`                              |
| `std/concurrent::__spawn_task`           | `__axle_stdlib_concurrent___spawn_task`                   |
| `std/system::exit`                       | `__axle_stdlib_system_exit`                               |

### 7.2. Implémentation

```rust
// axle_stdlib/build.rs
fn mangle_axle_to_ffi(
    module_path: &str,    // "std/io"
    symbol_path: &str,    // "File.readAll" ou "println"
) -> String {
    let module_flat = module_path
        .trim_start_matches("std/")
        .replace('/', "_")
        .to_ascii_lowercase();
    let symbol_flat = symbol_path.replace('.', "_");
    format!("__axle_stdlib_{}_{}", module_flat, symbol_flat)
}

#[cfg(test)]
mod tests {
    use super::mangle_axle_to_ffi;

    #[test]
    fn mangles_free_function() {
        assert_eq!(
            mangle_axle_to_ffi("std/io", "println"),
            "__axle_stdlib_io_println"
        );
    }

    #[test]
    fn mangles_method() {
        assert_eq!(
            mangle_axle_to_ffi("std/io", "File.readAll"),
            "__axle_stdlib_io_File_readAll"
        );
    }

    #[test]
    fn mangles_internal() {
        assert_eq!(
            mangle_axle_to_ffi("std/io", "__string_concat"),
            "__axle_stdlib_io___string_concat"
        );
    }

    #[test]
    fn mangles_nested_module() {
        assert_eq!(
            mangle_axle_to_ffi("std/collections/hash", "HashMap.get"),
            "__axle_stdlib_collections_hash_HashMap_get"
        );
    }

    #[test]
    fn casing_preserved_on_symbol() {
        assert_ne!(
            mangle_axle_to_ffi("std/io", "File.readAll"),
            mangle_axle_to_ffi("std/io", "file.readall")
        );
    }
}
```

### 7.3. Réservation du préfixe

Le sema refuse tout identifier user commençant par `__axle_stdlib_`. Le
parser refuse tout nom commençant par `__` en contexte de fonction libre
(`fn __foo()` interdit en user code, autorisé dans les `.axle` de la
stdlib).

---

## 8. Marshalling des types et des exceptions

### 8.1. Convention ABI universelle

**Toute fonction `native fn` a une signature Rust qui respecte les règles
suivantes** :

- Retour : soit un type C-primitive (`bool`, `i8`-`i64`, `f32`/`f64`, `()`,
  un type `#[repr(C)]`) soit `bool` si la fonction peut throw.
- Paramètres : types C-primitive ou types Axle marshallés (voir §8.2).
- Les fonctions `throws X` ont :
  - Un paramètre `out: *mut T` où `T` est le type de retour Axle.
  - Un paramètre `err: *mut AxleException`.
  - Un retour `bool` : `true` = succès, `false` = exception.

### 8.2. Table de marshalling

| Type Axle                    | Type Rust paramètre            | Type Rust retour        |
|------------------------------|--------------------------------|-------------------------|
| `void`                       | —                              | `()`                    |
| `boolean`                    | `bool`                         | `bool`                  |
| `i8`, `i16`, `i32`, `i64`    | idem Rust                      | idem Rust               |
| `f32`, `f64`                 | idem Rust                      | idem Rust               |
| `char`                       | `u32` (Unicode codepoint)       | `u32`                   |
| `string`                     | `AxleString`                   | `AxleString`            |
| `pointer<T>`                 | `*mut T` / `*const T`          | idem                    |
| `nullable<T>` (primitive)    | `AxleNullable<T>`              | `AxleNullable<T>`       |
| `nullable<T>` (pointer)      | `*const T` (null = None)       | `*const T`              |
| `array<T>` fixed size        | `*const T` + length séparée    | `*mut T` + length       |
| Classe `Foo` (handle)        | `*const Foo` / `*mut Foo`      | `*mut Foo`              |
| `Future<T>`                  | `*const AxleFuture`            | `*mut AxleFuture`       |
| `AsyncFuture<T>`             | `*const AxleAsyncFuture`       | `*mut AxleAsyncFuture`  |

### 8.3. Le type `AxleString`

```rust
// axle_stdlib/native/marshal.rs
#[repr(C)]
pub struct AxleString {
    pub data: *const u8,
    pub len: i64,
}

impl AxleString {
    /// Crée une AxleString qui possède ses données (allouée via le runtime).
    /// Le string Axle sera libéré par le runtime d'Axle (refcount ou drop).
    pub fn from_rust(s: String) -> Self {
        // SAFETY: on leak explicitement, la chaîne est transférée au runtime Axle.
        let boxed: Box<[u8]> = s.into_bytes().into_boxed_slice();
        let len = boxed.len() as i64;
        let data = Box::into_raw(boxed) as *const u8;
        Self { data, len }
    }

    /// Vue empruntée sur les données, sans consommer.
    pub fn as_str(&self) -> &str {
        unsafe {
            let slice = std::slice::from_raw_parts(self.data, self.len as usize);
            std::str::from_utf8_unchecked(slice)
        }
    }

    pub fn len(&self) -> usize { self.len as usize }
}
```

**Note** : l'ownership d'une `AxleString` est défini par la spec runtime.
Le détail précis (refcount ? arena ? heap-owned ?) est **orthogonal** à cet
audit — c'est la spec du premier rapport (HIR + ownership passes) qui le
tranche. Ici on suppose simplement que `AxleString::from_rust(s)` est la
convention pour retourner une string côté Axle.

### 8.4. Le type `AxleException`

```rust
// axle_stdlib/native/marshal.rs
#[repr(C)]
pub struct AxleException {
    /// Type d'exception (fully-qualified name, ex: "std/io::IOException")
    pub kind: AxleString,
    /// Message détaillé
    pub message: AxleString,
    /// Handle runtime pour stack trace (opaque)
    pub trace_handle: i64,
}

impl AxleException {
    pub fn io_exception(msg: &str) -> Self {
        Self {
            kind: AxleString::from_rust("std/io::IOException".to_string()),
            message: AxleString::from_rust(msg.to_string()),
            trace_handle: 0,
        }
    }

    pub fn file_not_found(path: &str) -> Self {
        Self {
            kind: AxleString::from_rust(
                "std/io::FileNotFoundException".to_string()
            ),
            message: AxleString::from_rust(
                format!("File not found: {}", path)
            ),
            trace_handle: 0,
        }
    }
}
```

### 8.5. Pattern de lowering codegen

Pour un appel Axle :

```axle
let content : string = file.readAll();   // throws IOException
```

Le codegen émet :

```llvm
; Alloca pour out & err
%out_alloca = alloca %AxleString
%err_alloca = alloca %AxleException

; Appel native fn
%ok = call i1 @__axle_stdlib_io_File_readAll(
    %File* %file_ptr,
    %AxleString* %out_alloca,
    %AxleException* %err_alloca
)

br i1 %ok, label %continue_block, label %throw_block

throw_block:
    %exc = load %AxleException, %AxleException* %err_alloca
    call void @__axle_runtime_throw_exception(%AxleException %exc)
    unreachable

continue_block:
    %content = load %AxleString, %AxleString* %out_alloca
    ; ... suite du code ...
```

Le codegen **ne sait pas** que `readAll` est native. Il consulte la
metadata, voit `is_native: true` + `throws: ["IOException"]`, et génère le
pattern out-param systématiquement. Pas de cas spécial dans le codegen :
c'est la règle universelle.

### 8.6. Cas sans `throws`

Une fonction `native fn` sans clause `throws` a une signature Rust sans
paramètre `err` ni bool de retour :

```axle
native fn print(s : string) : void;
```

devient

```rust
#[axle_native]
fn __axle_stdlib_io_print(s: AxleString) {
    print!("{}", s.as_str());
}
```

### 8.7. Vérification au build

`validate_module_coherence` (§5.5) vérifie pour chaque paire
(`native fn` Axle, `#[axle_native]` Rust) :

1. **Arité de base compatible** : params Axle + 2 si `throws` (out + err),
   + 0 sinon, doit = params Rust.
2. **Type de retour** : si `throws`, le Rust doit retourner `bool`. Sinon,
   type Rust = marshalling du type Axle.
3. **Types des paramètres positionnels** : chaque type Axle mappe à un
   unique type Rust par la table §8.2. Rejet si divergence.

Erreur typique émise :

```
error: signature mismatch for `std/io::File.readAll`

  Axle declaration (axle/io.axle:13):
    native fn readAll() : string throws IOException

  Expected Rust signature:
    fn __axle_stdlib_io_File_readAll(
        self_ptr: *const File,
        out: *mut AxleString,
        err: *mut AxleException,
    ) -> bool

  Found Rust signature (native/io.rs:42):
    fn __axle_stdlib_io_File_readAll(
        self_ptr: *const File,
    ) -> AxleString         ← missing `out`, `err`; wrong return type

  Hint: because `readAll` throws `IOException`, the Rust impl must use the
        out-parameter pattern. See docs/stdlib-ffi.md#exceptions.
```

---

## 9. Le prélude — les 3 classes de builtins

Le "builtin" au sens large couvre trois phénomènes distincts. Tous les
trois sont unifiés via la metadata stdlib, mais ils sont activés par des
mécanismes différents.

### 9.1. Classe 1 — Fonctions du prélude

**Définition** : fonctions stdlib auto-importées dans chaque fichier Axle.
Syntaxe d'appel : comme une fonction ordinaire.

```axle
// user code — aucun import nécessaire
println("hello");
exit(0);
let t : i64 = now();
```

**Mécanisme** :
1. La liste est dans `prelude.toml`, entrée `[free_functions]`.
2. Le build de la stdlib sérialise cette liste dans `stdlib_meta.bin`.
3. Au démarrage du process `axle`, `axle_cli` désérialise la metadata et
   injecte chaque entrée du prélude dans la `ScopeTree` globale du sema
   comme symbole `Function`.
4. Au sema, la résolution de `println("hello")` voit un Function symbol
   dans la scope globale, avec `ffi_symbol = "__axle_stdlib_io_println"`.
5. Au codegen, `emit_call` utilise le `ffi_symbol` de la metadata pour
   déclarer le bon extern avec la bonne signature.

**Propriétés** :
- Toute l'info est dans la metadata (P5 : zéro hardcoding).
- Ajouter une fonction au prélude = 1 ligne dans `prelude.toml` + une
  `native fn` déclarée dans le bon `.axle`.
- Pas de `register_builtins()` en code compilateur.

### 9.2. Classe 2 — Expressions à syntaxe spéciale

**Définition** : constructions syntaxiques du langage dont le parser
produit un `ExpressionKind` dédié, que sema/codegen **lowered** vers des
appels à des fonctions stdlib internes.

Les trois syntaxes concernées :

```axle
spawn expr                          // ExpressionKind::Spawn
async { /* block */ }               // ExpressionKind::AsyncBlock
await future                        // ExpressionKind::Await
```

**Mécanisme de lowering** :

Le lowering se fait lors de la construction du HIR (dans sema, pass de
lowering AST → HIR) :

```rust
// sema/pass3_typecheck/expr/spawn.rs (après refonte §1er rapport)
pub fn check_spawn_expression(
    ctx: &mut SemaCtx,
    inner: &AstExpr,
    span: Span,
) -> HirExpr {
    let hir_inner = check_expression(ctx, inner);
    let future_ty = HirType::Future(Box::new(hir_inner.ty.clone()));

    // Résolution : via la metadata stdlib, pas un match hardcodé.
    let spawn_target = ctx.stdlib_meta
        .internal_function(InternalRole::SpawnTask)
        .expect("stdlib metadata missing __spawn_task — corrupted build");

    HirExpr {
        id: ctx.alloc_node_id(),
        span,
        ty: future_ty,
        kind: HirExprKind::Call {
            target: HirCallTarget::Function(spawn_target.function_id),
            args: vec![wrap_in_closure(hir_inner)],
        },
    }
}
```

**Propriétés** :
- Le parser **ne change pas** : il continue à produire `ExpressionKind::Spawn`.
- Le sema connaît une **table `InternalRole → FunctionId`** peuplée par la
  metadata stdlib. Aucun nom de fonction en dur.
- Si un jour `spawn` change de sémantique (par exemple pool de threads vs
  greenthreads), il suffit de remplacer l'impl de `__spawn_task` — le
  lowering reste identique.

**Table de correspondance** (dans `prelude.toml`, section `[internal]`) :

| Syntaxe Axle          | `InternalRole`         | Fonction stdlib                    |
|-----------------------|------------------------|------------------------------------|
| `spawn expr`          | `SpawnTask`            | `std/concurrent::__spawn_task`     |
| `await future`        | `AwaitFuture`          | `std/concurrent::__await_future`   |
| `async { ... }`       | `MakeAsyncFuture`      | `std/concurrent::__make_async_future` |

### 9.3. Classe 3 — Opérateurs sur types stdlib

**Définition** : opérateurs du langage qui, pour certains types, sont
lowered vers des appels stdlib. Aujourd'hui hardcodés, dans le futur
lowered.

| Opérateur                  | Types concernés                       | `InternalRole`        | Fonction stdlib                          |
|----------------------------|---------------------------------------|-----------------------|------------------------------------------|
| `+` (String + String)      | `string`                              | `StringConcat`        | `std/io::__string_concat`                |
| `+` (T + String, String + T)| auto-stringify `T`                   | `StringifyAndConcat`  | `std/io::__stringify_and_concat`         |
| `arr[i]`                   | `array<T>`                            | `ArrayIndexGet`       | `std/collections::__array_index_get`     |
| `arr[i] = v`               | `array<T>`                            | `ArrayIndexSet`       | `std/collections::__array_index_set`     |
| `a..b`                     | numériques                            | `RangeExclusive`      | `std/collections::__range_exclusive`     |
| `a..=b`                    | numériques                            | `RangeInclusive`      | `std/collections::__range_inclusive`     |

**Mécanisme de lowering** — identique à la Classe 2, mais déclenché par
une opération binaire / indexation au lieu d'un keyword :

```rust
// sema/pass3_typecheck/expr/arith_binary.rs
pub fn check_arith_binary(
    ctx: &mut SemaCtx,
    op: ArithOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    // Cas spécial : String + String ou String + T ou T + String.
    if op == ArithOp::Add && involves_string(&lhs.ty, &rhs.ty) {
        return lower_string_concat(ctx, lhs, rhs, span);
    }
    // Reste : arith numérique normale.
    check_numeric_arith(ctx, op, lhs, rhs, span)
}

fn lower_string_concat(
    ctx: &mut SemaCtx,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    let target = ctx.stdlib_meta
        .internal_function(InternalRole::StringConcat)
        .expect("stdlib: __string_concat missing");

    HirExpr {
        id: ctx.alloc_node_id(),
        span,
        ty: HirType::String,
        kind: HirExprKind::Call {
            target: HirCallTarget::Function(target.function_id),
            args: vec![lhs, rhs],
        },
    }
}
```

### 9.4. Inventaire complet des builtins actuels à migrer

Tous les "builtins" hardcodés aujourd'hui, avec leur classe et leur
destination :

| Builtin actuel                  | Classe | Destination cible                        |
|---------------------------------|--------|------------------------------------------|
| `print(x)`                      | 1      | `std/io::print` (prélude)                |
| `println(x)`                    | 1      | `std/io::println` (prélude)              |
| `exit(code)`                    | 1      | `std/system::exit` (prélude)             |
| `sleep(ms)`                     | 1      | `std/system::sleep` (prélude)            |
| `now()`                         | 1      | `std/system::now` (prélude)              |
| `spawn expr`                    | 2      | `std/concurrent::__spawn_task`           |
| `async { ... }`                 | 2      | `std/concurrent::__make_async_future`    |
| `await fut`                     | 2      | `std/concurrent::__await_future`         |
| `str1 + str2`                   | 3      | `std/io::__string_concat`                |
| `arr[i]` (lookup)               | 3      | *reste inline LLVM* (perf-critical)      |
| `arr[i] = v` (set)              | 3      | *reste inline LLVM* (perf-critical)      |
| `a..b`                          | 3      | `std/collections::__range_exclusive`     |
| `a..=b`                         | 3      | `std/collections::__range_inclusive`     |
| `malloc(T, n)`                  | —      | reste keyword compilateur (allocation)   |
| `free(ptr)`                     | —      | reste keyword compilateur (desallocation)|

**Décision** : `arr[i]` reste inlined par le codegen plutôt que lowered
vers un appel stdlib, pour des raisons de performance (une boucle
serrée ne peut pas se permettre un call par accès). Les autres sont
systématiquement lowered.

---

## 10. Fin du hardcoding dans sema/codegen

Listing exhaustif de **tout ce qui est hardcodé aujourd'hui** et doit
disparaître.

### 10.1. À supprimer dans `axle_common`

**`crates/axle_common/src/stdlib.rs`** (le fichier entier) :

```rust
// AVANT — hardcoded
pub const STDLIB_MODULES: &[&str] = &["std/io", "std/concurrent", ...];
```

**Après** : fichier supprimé. La liste des modules vient de la metadata.

### 10.2. À supprimer dans `axle_sema`

**`crates/axle_sema/src/analyzer/builtins.rs`** : fichier supprimé. Tout
le contenu est remplacé par l'injection de prélude.

**`crates/axle_sema/src/analyzer/imports.rs:91-99`** :

```rust
// AVANT — hardcoded
fn is_known_builtin(name: &str) -> bool {
    matches!(name, fn_name::PRINT | fn_name::PRINTLN | fn_name::EXIT ...)
}
```

**Après** : remplacé par :

```rust
fn is_in_prelude(ctx: &SemaCtx, name: &str) -> bool {
    ctx.stdlib_meta.prelude.free_functions.contains_key(name)
}
```

**`crates/axle_sema/src/analyzer/imports.rs:64-82`** — `STDLIB_CACHE` :

```rust
// AVANT — réseau de Lazy et lecture disque
static STDLIB_CACHE: Lazy<HashMap<String, Vec<StdlibDecl>>> = Lazy::new(|| {
    let mut loader = StdlibLoader::new();
    for module in STDLIB_MODULES { /* re-lex, re-parse */ }
    // ...
});
```

**Après** : n'existe plus. Le sema a accès à `ctx.stdlib_meta` qui contient
**toute** la metadata, désérialisée une seule fois au start du process.

**`crates/axle_sema/src/stdlib_loader.rs`** : fichier supprimé dans cette
forme. Les structures `StdlibDecl`, `StdlibLoader` disparaissent. Remplacé
par l'usage direct de `StdlibMetadata` (§6.1).

**`crates/axle_sema/Cargo.toml`** :

```toml
# AVANT
axle_parser = { path = "../axle_parser" }  # for stdlib module loading
axle_lexer = { path = "../axle_lexer" }    # for stdlib module loading
```

**Après** : ces deux lignes supprimées. Le sema ne lex/parse plus rien —
il consomme la metadata déjà traitée.

### 10.3. À supprimer dans `axle_codegen`

**`crates/axle_codegen/src/ir/expressions.rs:278`** :

```rust
// AVANT — hardcoded
if name == labels::BUILTIN_PRINT || name == labels::BUILTIN_PRINTLN {
    return self.codegen_print_builtin(name, args);
}
```

**Après** : supprimé. Tout call est résolu par la metadata, `print` et
`println` n'ont rien de spécial : elles ont un `ffi_symbol` comme toutes
les `native fn`. Le codegen les appelle via le mécanisme standard.

**`crates/axle_codegen/src/runtime/stdlib_ffi.rs:58-67`** :

```rust
// AVANT — signature bidon
let fn_type = ptr_type.fn_type(
    &[ptr_type.into(), ptr_type.into()],
    false,
);
```

**Après** (§14) : signature dérivée de la metadata, types LLVM calculés
depuis les types HIR de la fonction.

**`crates/axle_codegen/src/ir/labels.rs`** — toutes les constantes
`BUILTIN_*` et `FN_SPAWN`, `FN_AWAIT`, etc. supprimées. Le codegen ne
connaît plus aucun nom de builtin par constante — il consulte la metadata.

### 10.4. Tableau récapitulatif

| Fichier                                          | Action   | Raison                         |
|--------------------------------------------------|----------|--------------------------------|
| `axle_common/src/stdlib.rs`                      | SUPPRIMÉ | liste générée par build        |
| `axle_sema/src/analyzer/builtins.rs`             | SUPPRIMÉ | prélude via metadata           |
| `axle_sema/src/stdlib_loader.rs`                 | SUPPRIMÉ | metadata déjà désérialisée     |
| `axle_sema/src/analyzer/imports.rs`              | REFACTORÉ| utilise metadata               |
| `axle_sema/Cargo.toml` (dep axle_parser/lexer)   | SUPPRIMÉ | plus de re-parsing             |
| `axle_codegen/src/runtime/stdlib_ffi.rs`         | REFONDU  | vraies signatures              |
| `axle_codegen/src/ir/expressions.rs` (builtins)  | SUPPRIMÉ | aucun cas spécial              |
| `axle_codegen/src/ir/labels.rs` (BUILTIN_*, FN_*)| NETTOYÉ  | plus de constantes hardcodées  |

### 10.5. Nouvelle API `SemaCtx` / `CgCtx` — injection de la metadata

```rust
// axle_sema/src/sema_ctx.rs
pub struct SemaCtx<'meta> {
    // ... autres champs ...
    pub stdlib_meta: &'meta StdlibMetadata,
}

impl<'meta> SemaCtx<'meta> {
    pub fn new(stdlib_meta: &'meta StdlibMetadata) -> Self {
        let mut ctx = Self { /* ... */, stdlib_meta };
        ctx.inject_prelude();
        ctx
    }

    fn inject_prelude(&mut self) {
        for (name, qn) in &self.stdlib_meta.prelude.free_functions {
            let hir_fn = self.stdlib_meta
                .lookup_function(&qn.module, &qn.name)
                .expect("prelude references missing function");
            self.scope.global_mut().define_function(name, hir_fn);
        }
        for (name, module) in &self.stdlib_meta.prelude.types {
            let hir_ty = self.stdlib_meta
                .lookup_type(module, name)
                .expect("prelude references missing type");
            self.scope.global_mut().define_type(name, hir_ty);
        }
    }

    pub fn lookup_internal(&self, role: InternalRole) -> &HirFunctionExport {
        self.stdlib_meta
            .internal_functions
            .get(&role)
            .and_then(|qn| self.stdlib_meta.lookup_function(&qn.module, &qn.name))
            .unwrap_or_else(|| panic!("stdlib metadata missing internal role {:?}", role))
    }
}
```

Ce `panic!` dans `inject_prelude` / `lookup_internal` est **acceptable**
parce qu'il signale une corruption de la metadata embarquée dans
`axle.exe`. Si ça arrive, c'est un bug du build de `axle.exe` lui-même,
pas un bug user : le binaire ne devrait jamais avoir été livré dans cet
état. On "fail loud" à l'avantage du développeur stdlib.

---

## 11. Linking du bitcode Axle stdlib

Les fonctions non-`native` de la stdlib (factories, glue, logique) sont
compilées **une seule fois** au build de `axle_stdlib`, et **linkées** à
chaque binaire user.

### 11.1. Principe — option (y) choisie

Au build de `axle_stdlib` :

```
fn fileNew(path : string) : File { ... }   (dans io.axle, non-native)
        │
        ▼  axle_codegen::compile_stdlib_module()
        │
        ▼
   stdlib.bc  contient  define %File* @fileNew(%AxleString %path) { ... }
```

Au build d'un binaire user :

```
main.axle contient   let f = fileNew("data.txt");
        │
        ▼  axle_codegen::Compiler::compile_to_ir()
        │
        ▼  main.bc  contient  declare %File* @fileNew(%AxleString)
                               (… appel à @fileNew …)
        │
        ▼  llvm-link main.bc stdlib.bc -o final.bc
        │
        ▼  llc final.bc -o final.o
        ▼  lld final.o libaxle_stdlib.a -o main.exe
```

### 11.2. Phase de linking détaillée

Dans `axle_cli/src/pipeline.rs` (après refonte) :

```rust
pub fn compile_to_binary(source: &str, path: &str, output: &Path) -> Result<(), CliError> {
    // 1. Frontend : lex + parse + imports.
    let ast = axle_frontend::build_program(source, path)?;

    // 2. Sema : AST -> HIR, typecheck. Reçoit la metadata stdlib.
    let stdlib_meta = axle_cli::stdlib::metadata();
    let hir = axle_sema::analyze(&ast, stdlib_meta)?;

    // 3. Memory passes (cf. rapport 1, §6).
    let hir = axle_memory::analyze(hir)?;

    // 4. Codegen user: HIR -> main.bc.
    let main_bc = axle_codegen::Compiler::new("main")
        .with_target(TargetSpec::host())
        .compile_to_bitcode(&hir)?;

    // 5. Matérialiser le bitcode et la static lib de la stdlib.
    let stdlib_bc_path = axle_cli::stdlib::materialize_bitcode()?;
    let stdlib_lib_path = axle_cli::stdlib::materialize_static_lib()?;

    // 6. Link LLVM : main.bc + stdlib.bc -> final.bc.
    let final_bc = run_llvm_link(&main_bc, &stdlib_bc_path)?;

    // 7. Compile final.bc -> final.o.
    let final_obj = compile_bitcode_to_object(&final_bc, output)?;

    // 8. Link final : final.o + libaxle_stdlib.a + libaxle_runtime.a -> binary.
    run_system_linker(&final_obj, &stdlib_lib_path, output)
}
```

### 11.3. Dead-code elimination

Un point important : le bitcode stdlib contient **toutes** les fonctions
non-native de **tous** les modules. Une application user qui n'importe
rien de `std/net` ne veut pas payer la taille de `std/net::httpGet` dans
son binaire.

**Solution** : LTO (Link-Time Optimization) + `internalize`. Après
`llvm-link main.bc stdlib.bc`, on passe `opt -internalize
-internalize-public-api-list=main,... final.bc` qui marque toutes les
fonctions non-atteignables comme internes, puis `-globaldce` les supprime.

En pratique, `llc` fait tout ça automatiquement à `-O2` / `-O3`.

**Conséquence** : les binaires user sont de taille optimale. Une app qui
utilise juste `println` n'embarque pas le code de `std/net` ni de
`std/concurrent`.

### 11.4. Symboles Rust non-référencés

M�me question pour `libaxle_stdlib.a` : la static archive contient des
`.o` Rust pour **toutes** les méthodes FFI. Le linker système (`lld`)
pratique déjà le dead-code elimination par défaut sur les archives (`.a`)
— un `.o` non-référencé n'est pas inclus dans le binaire final.

Pour forcer ce comportement de façon portable :
- **ld/lld** : `--gc-sections` (actif par défaut en mode release).
- **MSVC (lld-link)** : `/OPT:REF` (actif par défaut en mode release).

### 11.5. Vérification en CI

Un test dans la CI mesure la taille d'un binaire user minimal :

```rust
#[test]
fn minimal_binary_is_small() {
    let source = r#"
        fn main() : void {
            println("hello");
        }
    "#;
    let output = compile_to_binary(source).unwrap();
    let size = std::fs::metadata(&output).unwrap().len();
    assert!(
        size < 500_000,   // 500 Kb
        "minimal binary size {} exceeds budget 500 Kb — dead-code elimination broken",
        size
    );
}
```

Si un jour un changement casse DCE (par ex. en ajoutant `#[used]` partout
par erreur), ce test détecte la régression immédiatement.

---

## 12. Enforcement de `Visibility::Private`

### 12.1. Problème actuel

Aujourd'hui `Visibility::Private` est parsé mais jamais vérifié. Le user
peut écrire :

```axle
import { BufferedReader } from "std/io";
fn main() : void {
    let br : BufferedReader = bufferedReaderNew(0);
    br.inner = 42;              // ❌ DEVRAIT ÊTRE REFUSÉ
    br.readLine();              // segfault : handle corrompu
}
```

### 12.2. Règle cible

Une classe a des champs/méthodes avec une `Visibility`. Le sema enforce :

- **`Public`** (défaut si pas précisé) : accessible depuis n'importe quel
  module.
- **`Private`** : accessible uniquement depuis le module où la classe est
  déclarée.
- **`Protected`** : accessible depuis le module où la classe est déclarée
  + depuis les modules qui déclarent une classe qui hérite.

### 12.3. Implémentation

Dans `sema/pass3_typecheck/expr/field_access.rs` :

```rust
pub fn check_field_access(
    ctx: &mut SemaCtx,
    object: &AstExpr,
    field_name: &str,
    span: Span,
) -> HirExpr {
    let hir_obj = check_expression(ctx, object);
    let field = ctx.types.resolve_field(&hir_obj.ty, field_name, span);

    // Vérification de visibilité.
    if !is_field_visible_from(ctx, &field, &hir_obj.ty) {
        ctx.err(SemanticError::private_field_access {
            field: field_name.to_string(),
            owner: type_display_name(&hir_obj.ty),
            decl_module: field.owner_module.clone(),
            access_module: ctx.current_module.clone(),
            span,
        });
    }

    // ... construire HirExpr::Field ...
}

fn is_field_visible_from(
    ctx: &SemaCtx,
    field: &ResolvedField,
    owner_ty: &HirType,
) -> bool {
    match field.visibility {
        Visibility::Public    => true,
        Visibility::Private   => field.owner_module == ctx.current_module,
        Visibility::Protected => {
            field.owner_module == ctx.current_module
                || ctx.current_class_extends(field.owner_module.as_str())
        }
    }
}
```

### 12.4. Déclaration des champs privés

Dans `axle/io.axle` :

```axle
class BufferedReader {
    // Handle runtime — inaccessible aux users.
    private inner : i64,

    native fn readLine() : string throws IOException;
    native fn close() : void throws IOException;
}
```

Le parser reconnaît `private` / `public` / `protected` (déjà le cas
aujourd'hui pour les champs de struct, cf. `axle_parser/src/declarations/
structs.rs:363`). Reste à propager la Visibility dans le `ClassMember::Field`
et à la vérifier (sema).

### 12.5. Cas particulier — fonctions stdlib internes

Les `native fn` préfixées `__` (Classe 2 / 3) doivent être inaccessibles
au code user, même si elles sont déclarées dans un `.axle` stdlib (donc
"public" au sens de Visibility).

**Règle supplémentaire** : le sema refuse toute référence à un identifier
commençant par `__` dans du code user.

```rust
// sema/pass3_typecheck/expr/identifier.rs
pub fn check_identifier_expression(
    ctx: &mut SemaCtx,
    name: &str,
    span: Span,
) -> HirExpr {
    if name.starts_with("__") && !ctx.current_module_is_stdlib() {
        ctx.err(SemanticError::reserved_identifier {
            name: name.to_string(),
            reason: "Identifiers starting with `__` are reserved for the compiler and standard library".into(),
            span,
        });
        return HirExpr::error(span);
    }
    // ... résolution normale ...
}
```

La stdlib elle-même peut référencer `__string_concat` (par exemple depuis
une factory Axle), parce que `ctx.current_module_is_stdlib()` est vrai à
ce moment-là. Du code user ne peut jamais, même par accident.

### 12.6. Scope — non bloquant pour le reste de l'audit

Cette section est **un prerequis** mais pas le cœur de l'audit stdlib. La
règle est simple (quelques dizaines de lignes dans `sema`), testable en
isolation, et orthogonale aux autres changements. Elle peut être
implémentée en parallèle des autres phases.

---

## 13. Keywords réservés et shadowing

### 13.1. Décision arrêtée

Les fonctions du prélude sont **réservées au niveau des fonctions libres**
uniquement. Les méthodes de classe avec le même nom sont autorisées.

| Code user                                      | Statut    |
|------------------------------------------------|-----------|
| `fn println(x : i32) : void { ... }`           | ❌ Erreur |
| `class Foo { fn println() { ... } }`           | ✅ OK     |
| `class Foo { fn spawn() : Task { ... } }`      | ✅ OK     |
| `let foo : Foo = new Foo(); foo.println();`    | ✅ OK     |
| `let foo : Foo = new Foo(); this.println();`   | ✅ OK (dans une méthode de Foo) |
| `let x = println;` (utilise comme first-class) | ❌ Erreur (réservé) |

### 13.2. Règle de résolution dans une méthode

Dans le corps d'une méthode d'une classe `C`, `println(x)` (sans `this.`)
résout vers **la fonction libre du prélude**, pas vers la méthode `C.println`.

```axle
class Logger {
    fn println(msg : string) : void {
        this.writeToFile(msg);   // méthode de Self
        println(msg);             // le builtin — pas de récursion infinie
    }
}
```

Cette règle vient de la Zone 1 de la conversation préparatoire
(option c) : "résoudre vers le prélude (prélude global, Self.println
nécessite `this.`)".

### 13.3. Implémentation

Dans `sema/pass3_typecheck/expr/function_call.rs` :

```rust
pub fn check_function_call(
    ctx: &mut SemaCtx,
    callee: &AstExpr,
    args: &[AstExpr],
    span: Span,
) -> HirExpr {
    // Cas : callee est un identifier simple (pas une méthode).
    if let AstExprKind::Identifier(name) = &callee.kind {
        return check_identifier_call(ctx, name, args, span);
    }
    // Cas : méthode — `obj.method(...)` ou `this.method(...)`.
    check_method_call_expression(ctx, callee, args, span)
}

fn check_identifier_call(
    ctx: &mut SemaCtx,
    name: &str,
    args: &[AstExpr],
    span: Span,
) -> HirExpr {
    // 1. Cherche dans le scope courant (locals, params, nested fns).
    if let Some(local) = ctx.scope.lookup_local(name) { /* ... */ }

    // 2. Cherche dans le scope global (prélude + fns déclarées par l'user
    //    au top-level).
    if let Some(global_fn) = ctx.scope.lookup_global_function(name) {
        return emit_call_to_global(ctx, global_fn, args, span);
    }

    // NOTE : on NE cherche PAS dans les méthodes de la classe enclosing.
    // Pour appeler `this.method`, il faut écrire `this.method(...)`.

    ctx.err(SemanticError::undefined_function(name.to_string(), span));
    HirExpr::error(span)
}
```

### 13.4. Validation au parsing des .axle user

Le parser doit refuser les déclarations `fn <prelude_name>` au top-level :

```rust
// parser/declarations/functions.rs
fn parse_function_declaration(
    parser: &mut Parser,
) -> Result<FunctionDecl, ParseError> {
    let name = parser.expect_identifier()?;
    // Vérification contre le prélude.
    if is_prelude_name(&name) {
        return Err(ParseError::reserved_keyword_as_function(name, parser.span()));
    }
    // ... suite du parsing ...
}
```

`is_prelude_name` consulte une liste statique produite par `build.rs` de
`axle_cli`, ou plus simplement une liste générée dans un fichier
`prelude_names.rs` inclus via `include!`. Le parser n'a pas besoin de
désérialiser toute la metadata — juste la liste des noms.

```rust
// Fichier généré par axle_cli/build.rs
// target/axle_stdlib_compiled/prelude_names.rs
pub const PRELUDE_FREE_FUNCTION_NAMES: &[&str] = &[
    "print", "println", "exit", "sleep", "now",
];
```

### 13.5. Pourquoi cette règle

- **Simple à expliquer** : "un fichier user ne peut pas avoir de fonction
  libre portant un nom du prélude". Point.
- **Cohérente avec l'intuition** : `println` est un mot du langage au même
  titre que `return` ou `if`.
- **Laisse de la flexibilité** : un user qui veut absolument un `println`
  custom peut l'implémenter comme méthode d'une classe (`Logger.println`)
  et l'appeler via `logger.println(...)`.
- **Prévisible** : pas de surprise de résolution où "mon `println`" vs "le
  `println` du prélude" serait choisi selon des règles de scoping
  compliquées.

---

## 14. Vraies signatures FFI en codegen

### 14.1. Le problème actuel résumé

```rust
// AVANT — signature bidon universelle
let fn_type = ptr_type.fn_type(&[ptr_type.into(), ptr_type.into()], false);
```

Toutes les fonctions stdlib sont `(i8*, i8*) -> i8*`. Absurde au niveau
ABI. Même si les symboles existaient, les appels produiraient du
comportement indéfini.

### 14.2. Architecture cible

Au codegen, quand on doit déclarer un extern pour une fonction stdlib, on :

1. Consulte la metadata pour récupérer la **vraie signature Axle**.
2. Applique la convention de marshalling (§8) pour calculer la **signature
   Rust attendue**.
3. Traduit cette signature Rust en **signature LLVM** via la même table de
   types que le reste du codegen.

```rust
// codegen/src/emit/expr/call.rs
fn emit_stdlib_call<'ctx>(
    ctx: &mut CgCtx<'ctx>,
    fn_export: &HirFunctionExport,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // 1. Déclarer l'extern (idempotent — si déjà déclaré, récupère).
    let llvm_fn = ensure_stdlib_extern_declared(ctx, fn_export)?;

    // 2. Emit les args, insérer l'out-param + err si throws.
    let arg_values = build_stdlib_call_arguments(ctx, fn_export, args)?;

    // 3. Émettre le call.
    let call_site = ctx.builder.build_call(llvm_fn, &arg_values, "stdlib_call")?;

    // 4. Si throws, brancher sur le flag de retour.
    if !fn_export.throws.is_empty() {
        return build_stdlib_throws_dispatch(ctx, fn_export, call_site, &arg_values);
    }

    // 5. Sinon, retourner la valeur de retour directement.
    Ok(extract_return_value(call_site, fn_export))
}

fn ensure_stdlib_extern_declared<'ctx>(
    ctx: &mut CgCtx<'ctx>,
    fn_export: &HirFunctionExport,
) -> Result<FunctionValue<'ctx>, CodegenError> {
    let ffi_name = fn_export.ffi_symbol.as_deref()
        .expect("stdlib function without ffi_symbol — metadata corruption");

    if let Some(existing) = ctx.module.get_function(ffi_name) {
        return Ok(existing);
    }

    let llvm_type = build_llvm_function_type(ctx, fn_export)?;
    let fn_value = ctx.module.add_function(ffi_name, llvm_type, None);
    Ok(fn_value)
}

fn build_llvm_function_type<'ctx>(
    ctx: &CgCtx<'ctx>,
    fn_export: &HirFunctionExport,
) -> Result<FunctionType<'ctx>, CodegenError> {
    let mut param_types: Vec<BasicMetadataTypeEnum> = fn_export.params
        .iter()
        .map(|p| marshal_type_to_llvm_param(ctx, p))
        .collect::<Result<_, _>>()?;

    // Ajoute les out/err params si fonction throws.
    if !fn_export.throws.is_empty() {
        param_types.push(llvm_ptr_type(ctx));   // out: *mut T
        param_types.push(llvm_ptr_type(ctx));   // err: *mut AxleException
    }

    // Détermine le type de retour.
    let return_type = if !fn_export.throws.is_empty() {
        ctx.context.bool_type().into()           // bool pour les throws
    } else {
        marshal_type_to_llvm_return(ctx, &fn_export.return_type)?
    };

    Ok(match return_type {
        BasicTypeEnum::IntType(t)    => t.fn_type(&param_types, false),
        BasicTypeEnum::FloatType(t)  => t.fn_type(&param_types, false),
        BasicTypeEnum::PointerType(t)=> t.fn_type(&param_types, false),
        BasicTypeEnum::StructType(t) => t.fn_type(&param_types, false),
        BasicTypeEnum::ArrayType(t)  => t.fn_type(&param_types, false),
        BasicTypeEnum::VectorType(t) => t.fn_type(&param_types, false),
    })
}
```

### 14.3. Table de marshalling Axle → LLVM

```rust
// codegen/src/types/marshal.rs
fn marshal_type_to_llvm_param<'ctx>(
    ctx: &CgCtx<'ctx>,
    ty: &HirTypeRef,
) -> Result<BasicMetadataTypeEnum<'ctx>, CodegenError> {
    match ty {
        HirTypeRef::Bool   => Ok(ctx.context.bool_type().into()),
        HirTypeRef::I8     => Ok(ctx.context.i8_type().into()),
        HirTypeRef::I16    => Ok(ctx.context.i16_type().into()),
        HirTypeRef::I32    => Ok(ctx.context.i32_type().into()),
        HirTypeRef::I64    => Ok(ctx.context.i64_type().into()),
        HirTypeRef::F32    => Ok(ctx.context.f32_type().into()),
        HirTypeRef::F64    => Ok(ctx.context.f64_type().into()),
        HirTypeRef::String => Ok(axle_string_struct_type(ctx).into()),
        HirTypeRef::Class(_) | HirTypeRef::Struct(_) =>
            Ok(ctx.context.ptr_type(Default::default()).into()),
        HirTypeRef::Void   => Err(CodegenError::invalid_param_type("void in param position")),
        // ... autres ...
    }
}

fn axle_string_struct_type<'ctx>(ctx: &CgCtx<'ctx>) -> StructType<'ctx> {
    // %AxleString = type { i8*, i64 }  — matches #[repr(C)] AxleString.
    ctx.context.struct_type(&[
        ctx.context.ptr_type(Default::default()).into(),
        ctx.context.i64_type().into(),
    ], false)
}
```

### 14.4. Vérification au build

Le validateur (§5.5) vérifie que chaque signature Axle, lowered par cette
table, produit **exactement** la signature Rust annotée `#[axle_native]`.
Divergence = erreur de build, avec message actionnable.

### 14.5. Test de non-régression

```rust
// codegen/tests/stdlib_ffi_signatures.rs
#[test]
fn println_signature_is_void_axlestring() {
    let module = compile_program_with_stdlib("fn main() { println(\"x\"); }");
    let println_fn = module.get_function("__axle_stdlib_io_println").unwrap();
    let sig = println_fn.get_type();
    assert_eq!(sig.count_param_types(), 1);
    // AxleString = { i8*, i64 }
    let first_param = sig.get_param_types()[0];
    assert!(first_param.is_struct_type());
    assert_eq!(sig.get_return_type(), None);   // void
}

#[test]
fn file_read_all_signature_has_out_and_err() {
    let module = compile_program_with_stdlib(
        "import { File } from \"std/io\";
         fn main() : void {
             let f : File = fileNew(\"data.txt\");
             let s : string = f.readAll();
         }"
    );
    let fn_sig = module.get_function("__axle_stdlib_io_File_readAll").unwrap().get_type();
    // Expected: (*const File, *mut AxleString, *mut AxleException) -> i1
    assert_eq!(fn_sig.count_param_types(), 3);
    assert_eq!(fn_sig.get_return_type().unwrap(), bool_type.into());
}
```

---

## 15. Workflow DX — ajouter une fonction stdlib

### 15.1. Scénarios couverts

Un dev stdlib a trois actions possibles :

1. **Ajouter une `native fn`** (nouvelle fonction bas niveau).
2. **Ajouter une fonction Axle normale** (factory, glue).
3. **Ajouter au prélude** (la fonction doit être auto-importée).

### 15.2. Workflow 1 — Nouvelle `native fn`

Exemple : ajouter `File.checksum() : i64 throws IOException`.

**Étape A — éditer `axle/io.axle`** :

```axle
class File {
    private path : string,
    native fn exists() : boolean;
    // ... existant ...
    native fn checksum() : i64 throws IOException;   // NOUVELLE LIGNE
}
```

**Étape B — `cargo build -p axle_stdlib`** (échoue avec message actionnable) :

```
error: native function `std/io::File.checksum` is declared in `axle/io.axle`
       but has no Rust implementation.

       Expected Rust symbol: __axle_stdlib_io_File_checksum
       Axle declaration:     axle/io.axle:18

       To fix, add to native/io.rs:

       #[axle_native]
       fn __axle_stdlib_io_File_checksum(
           self_ptr: *const File,
           out: *mut i64,
           err: *mut AxleException,
       ) -> bool {
           todo!("implement File.checksum")
       }
```

**Étape C — copier-coller dans `native/io.rs` et implémenter** :

```rust
#[axle_native]
fn __axle_stdlib_io_File_checksum(
    self_ptr: *const File,
    out: *mut i64,
    err: *mut AxleException,
) -> bool {
    let file = unsafe { &*self_ptr };
    match compute_file_checksum(file.path_str()) {
        Ok(chk) => {
            unsafe { *out = chk as i64; }
            true
        }
        Err(e) => {
            unsafe { *err = AxleException::io_exception(&e.to_string()); }
            false
        }
    }
}
```

**Étape D — `cargo build -p axle_stdlib`** : succès. La metadata,
le bitcode et la static archive sont régénérés.

**Étape E — rebuild `axle.exe`** (optionnel, s'il n'a pas de `rerun-if-changed`
sur target/) :

```
cargo build -p axle_cli
```

### 15.3. Workflow 2 — Fonction Axle normale

Exemple : ajouter `fn readLines(f : File) : array<string>`.

**Étape A — éditer `axle/io.axle`** :

```axle
fn readLines(f : File) : array<string> throws IOException {
    let content : string = f.readAll();
    return content.split("\n");
}
```

**Étape B — `cargo build -p axle_stdlib`** : passe directement (pas de
nouvelle `native fn`, donc pas de validation FFI à faire). Le bitcode
inclut maintenant `@readLines`.

**Étape C — rebuild `axle.exe`**.

### 15.4. Workflow 3 — Ajouter au prélude

Exemple : rendre `readLines` auto-importé.

**Étape A — éditer `axle/prelude.toml`** :

```toml
[free_functions]
print       = "std/io"
println     = "std/io"
readLines   = "std/io"     # NOUVELLE LIGNE
exit        = "std/system"
# ...
```

**Étape B — `cargo build -p axle_stdlib`** : la metadata est régénérée,
le prélude inclut `readLines`.

**Étape C — rebuild `axle.exe`**.

### 15.5. Messages d'erreur — tableau récapitulatif

Tous les messages d'erreur émis par `build.rs` de `axle_stdlib` :

| Condition                                              | Message                                      |
|--------------------------------------------------------|----------------------------------------------|
| Fichier `.axle` non parsable                           | Erreur parse avec ligne/col (via ariadne)    |
| Fichier `.axle` avec erreur sémantique                 | Erreur sema avec ligne/col                   |
| `native fn` Axle sans `#[axle_native]` Rust            | « missing native impl » + stub copyable      |
| `#[axle_native]` Rust sans `native fn` Axle            | « orphan native impl »                       |
| Signatures divergentes                                 | « signature mismatch » avec expected/found   |
| Type Axle non-marshallable (ex: `Tuple` dans native)   | « unsupported marshalling »                  |
| Fichier `native/X.rs` présent mais pas `axle/X.axle`   | « orphan native module »                     |
| Entrée `prelude.toml` référence fn inexistante         | « prelude references undefined function »    |
| Deux `.axle` ou deux `.rs` avec le même `module_path`  | « duplicate module »                         |

Chaque message indique le fichier + ligne + une action concrète à effectuer.

### 15.6. Boucle dev quotidienne

Avec ce workflow :

- 95 % des ajouts de fonctions stdlib = éditer 2 fichiers (`.axle` + `.rs`) +
  `cargo build -p axle_stdlib`.
- Erreur au build = message actionnable, pas besoin de deviner.
- Erreur impossible de shipping : si ça build, c'est cohérent.
- Zéro fichier auto-généré à côté du code source (tout va dans `target/`).
- IDE (rust-analyzer) voit `#[axle_native]` comme un attribut normal avec
  la macro expanded vers `#[no_mangle] pub extern "C" fn`. Autocomplete
  fonctionne.

---

## 16. Plan de migration incrémental

La refonte est non-triviale mais peut se faire **par phases**, chacune
indépendante et validée avant de passer à la suivante.

### Phase 1 — Infrastructure Rust + macro `#[axle_native]` (1 semaine)

Objectif : pouvoir annoter une fonction Rust et générer le bon symbole.

- [ ] Créer crate `axle_stdlib_macros` (proc-macro `#[axle_native]`).
- [ ] Créer `native/marshal.rs` avec `AxleString` et `AxleException`.
- [ ] Rendre la macro génératrice de `#[no_mangle] pub extern "C" fn`.
- [ ] Test : une fonction annotée produit le bon symbole dans un binaire.

**Critère de fin** : on peut écrire en Rust une fonction
`#[axle_native] fn __axle_stdlib_io_println(s: AxleString)` et
`nm libaxle_stdlib.a | grep axle_stdlib_io_println` la trouve.

### Phase 2 — Réorganisation du crate `axle_stdlib` (3 jours)

- [ ] Déplacer `src/io.axle` → `axle/io.axle` (et tous les .axle).
- [ ] Déplacer `src/io.rs` → `native/io.rs` (et tous les .rs FFI).
- [ ] Créer `axle/prelude.toml`.
- [ ] Mettre à jour `Cargo.toml`, `src/lib.rs`, documenter la structure
  dans `README.md`.
- [ ] `cargo check -p axle_stdlib` doit toujours passer.

**Critère de fin** : la structure est conforme à §4.2, le crate compile
toujours (aucune logique changée, juste déplacement + renommage).

### Phase 3 — Annoter les impls Rust existantes (1 semaine)

Tâche mécanique : passer sur les 1086 lignes Rust existantes et ajouter
`#[axle_native]` + renommer vers la convention FFI.

- [ ] Pour chaque méthode Rust, trouver le `native fn` Axle correspondant.
- [ ] Renommer en `__axle_stdlib_{module}_{ClassName}_{method_name}`.
- [ ] Ajuster les signatures pour respecter le marshalling (§8).
- [ ] Tests unitaires Rust (dans `native/tests/`) : chaque fonction testée
  en isolation.

**Critère de fin** : toutes les méthodes Rust du crate stdlib sont
annotées `#[axle_native]`, les symboles visibles via `nm`.

### Phase 4 — Build.rs : Étapes 1 et 2 (Enumerate + parse/typecheck) (1 semaine)

- [ ] Écrire `build.rs` avec `enumerate_stdlib_modules`.
- [ ] Parser les `.axle` en AST.
- [ ] Appeler `axle_sema::analyze_module`. (À ce stade, sema est toujours
  dans son état actuel — pas refondu. On peut utiliser `analyze` générique.)
- [ ] Échec de build si un `.axle` est mal formé.

**Critère de fin** : `cargo build -p axle_stdlib` refuse un `.axle` invalide
avec un message clair, et passe sur un `.axle` valide.

### Phase 5 — Build.rs : Étapes 3 et 4 (collect + validate natifs) (1 semaine)

- [ ] `collect_native_symbols` parse les `.rs` avec `syn`.
- [ ] `validate_module_coherence` vérifie 1:1 + signatures.
- [ ] Messages d'erreur actionnables.

**Critère de fin** : `cargo build -p axle_stdlib` refuse un crate où une
`native fn` Axle n'a pas d'impl Rust (ou vice versa), avec le message
copyable.

### Phase 6 — Build.rs : Étape 6 (compile bitcode) (2 semaines)

Dépendance forte sur le codegen — voir §1er rapport. Si le HIR n'est pas
prêt, on peut utiliser le pipeline actuel (AST → LLVM direct) comme base.

- [ ] Ajouter `axle_codegen::Compiler::compile_stdlib_module`.
- [ ] Émettre en mode LTO-friendly.
- [ ] Produire `stdlib.bc`.

**Critère de fin** : `ls target/axle_stdlib_compiled/` montre `stdlib.bc`,
taille non nulle.

### Phase 7 — Metadata (Étape 5 dans build.rs) + consommation (2 semaines)

- [ ] Définir `StdlibMetadata` + types sérialisables.
- [ ] Sérialiser dans `build.rs` via bincode.
- [ ] `axle_cli/build.rs` : émet les `cargo:rustc-env` pour que
  `include_bytes!` trouve la metadata.
- [ ] `axle_cli/src/stdlib.rs` : `metadata()` désérialise au premier appel.
- [ ] Injection du prélude dans sema via `SemaCtx::inject_prelude`.

**Critère de fin** : un programme user `fn main() { println("x"); }` passe
le sema sans `register_builtins` hardcoded.

### Phase 8 — Suppression du hardcoding (1 semaine)

- [ ] Supprimer `axle_common/src/stdlib.rs`.
- [ ] Supprimer `axle_sema/src/analyzer/builtins.rs`.
- [ ] Supprimer `axle_sema/src/stdlib_loader.rs`.
- [ ] Supprimer la dépendance `axle_parser`/`axle_lexer` de `axle_sema`.
- [ ] Supprimer les constantes `BUILTIN_*`, `FN_*` de `axle_codegen`.
- [ ] Supprimer les court-circuits `if name == "println" { ... }`.

**Critère de fin** : grep `BUILTIN_\|is_known_builtin\|STDLIB_MODULES`
retourne 0 résultat hors tests et doc.

### Phase 9 — Vraies signatures FFI (1 semaine)

- [ ] Refondre `declare_stdlib_imports` pour utiliser la metadata.
- [ ] Implémenter `build_llvm_function_type` (§14.2).
- [ ] Implémenter le pattern out-param + err (§8.5).

**Critère de fin** : le test `file_read_all_signature_has_out_and_err`
(§14.5) passe.

### Phase 10 — Linking du bitcode stdlib (1 semaine)

- [ ] Dans `axle_cli/pipeline.rs`, implémenter `run_llvm_link`.
- [ ] Matérialiser `stdlib.bc` et `libaxle_stdlib.a` en temp.
- [ ] Passer les bons args au linker système.
- [ ] Test : un programme user qui utilise `File.readAll()` compile et run.

**Critère de fin** : un binaire user produit, exécuté, affiche le contenu
d'un fichier. Aucun symbole non-résolu au linking.

### Phase 11 — Keywords réservés + Visibility enforcement (3 jours)

- [ ] Parser refuse `fn <prelude_name>` (§13.4).
- [ ] Sema refuse `__xxx` depuis user code (§12.5).
- [ ] Sema enforce `Visibility::Private` sur les field accesses (§12.3).

**Critère de fin** : les 3 tests :

```axle
fn println(x : i32) : void { }                       // ❌ Error
let x = __string_concat("a", "b");                    // ❌ Error
br.inner = 42;                                        // ❌ Error
```

émettent des erreurs sema claires.

### Phase 12 — Classe 2 + 3 lowering (2 semaines)

- [ ] Remplacer `codegen_spawn`, `codegen_await`, `codegen_async_block`
  par un lowering vers des appels stdlib.
- [ ] Remplacer le routing `String + String` dans codegen par un lowering
  vers `__string_concat`.
- [ ] Tests : `spawn foo()` compile et émet un call à
  `__axle_stdlib_concurrent___spawn_task`.

**Critère de fin** : aucune des syntaxes spéciales n'est connue du codegen
par un nom en dur. Tout passe par `ctx.stdlib_meta.lookup_internal(role)`.

### Phase 13 — Nettoyage et documentation (1 semaine)

- [ ] Tous les `TODO`/`FIXME`/`MVP` liés à la stdlib adressés ou marqués.
- [ ] README.md du crate `axle_stdlib` complet.
- [ ] Doc `docs/stdlib-ffi.md` : spec de la convention FFI, liste des
  types marshallables, exemples.
- [ ] Tests de régression pour chaque classe de builtin.

### Timeline agrégée

| Phase | Durée       | Dépendances     |
|-------|-------------|-----------------|
| 1     | 1 semaine   | —               |
| 2     | 3 jours     | —               |
| 3     | 1 semaine   | Phase 1         |
| 4     | 1 semaine   | Phase 2         |
| 5     | 1 semaine   | Phases 3, 4     |
| 6     | 2 semaines  | Phase 4, codegen|
| 7     | 2 semaines  | Phase 6         |
| 8     | 1 semaine   | Phase 7         |
| 9     | 1 semaine   | Phases 7, 8     |
| 10    | 1 semaine   | Phase 9         |
| 11    | 3 jours     | Phase 7         |
| 12    | 2 semaines  | Phase 9         |
| 13    | 1 semaine   | Phase 12        |

**Total estimé** : environ 13 semaines (3 mois) pour un dev solo, moins en
parallélisant. Les phases 1-2-3 peuvent démarrer en parallèle avec le travail
de refonte sema/codegen (rapports 1 et 2). Les phases 6-9 sont bloquantes
sur le HIR.

---

## 17. Annexes

### A. Liste exhaustive des fichiers créés / modifiés / supprimés

**Créés** :

- `crates/axle_stdlib/build.rs`
- `crates/axle_stdlib/axle/prelude.toml`
- `crates/axle_stdlib/axle/system.axle` (nouveau module : exit, sleep, now, env)
- `crates/axle_stdlib/native/mod.rs`
- `crates/axle_stdlib/native/marshal.rs`
- `crates/axle_stdlib/native/system.rs`
- `crates/axle_stdlib_macros/` (nouveau crate proc-macro)
- `crates/axle_hir/src/stdlib_metadata.rs` (structures sérialisables)
- `crates/axle_cli/src/stdlib.rs` (embedded + désérialisation)

**Déplacés (sans changement de logique)** :

- `crates/axle_stdlib/src/{io,collections,concurrent,net}.axle`
  → `crates/axle_stdlib/axle/*.axle`
- `crates/axle_stdlib/src/{io,collections,concurrent,net,errors}.rs`
  → `crates/axle_stdlib/native/*.rs`

**Modifiés** :

- `crates/axle_stdlib/Cargo.toml` — build-dependencies, structure
- `crates/axle_stdlib/src/lib.rs` — juste re-exports
- `crates/axle_sema/src/sema_ctx.rs` — inject_prelude, lookup_internal
- `crates/axle_sema/src/analyzer/imports.rs` — lit metadata au lieu du disque
- `crates/axle_sema/Cargo.toml` — retirer axle_parser, axle_lexer
- `crates/axle_codegen/src/runtime/stdlib_ffi.rs` — vraies signatures
- `crates/axle_codegen/src/emit/expr/call.rs` — emit_stdlib_call
- `crates/axle_codegen/src/types/marshal.rs` — marshal Axle types → LLVM
- `crates/axle_codegen/src/lib.rs` — Compiler::compile_stdlib_module
- `crates/axle_cli/build.rs` — export des paths d'artefacts
- `crates/axle_cli/src/pipeline.rs` — link bitcode + static lib

**Supprimés** :

- `crates/axle_common/src/stdlib.rs`
- `crates/axle_sema/src/analyzer/builtins.rs`
- `crates/axle_sema/src/stdlib_loader.rs`
- `crates/axle_sema/src/analyzer/imports.rs` (fonction `is_known_builtin`, cache `STDLIB_CACHE`)
- Toute constante `BUILTIN_*`, `FN_SPAWN`, `FN_AWAIT`, etc. dans `axle_codegen/src/ir/labels.rs`

### B. Checklist de validation finale

Au terme de la migration (fin phase 13), les 10 assertions suivantes
doivent être toutes vraies :

- [ ] `grep -rn "STDLIB_MODULES\|is_known_builtin\|register_builtins" crates/` retourne 0.
- [ ] `grep -rn "BUILTIN_PRINT\|BUILTIN_PRINTLN\|FN_SPAWN\|FN_AWAIT" crates/` retourne 0.
- [ ] `axle_sema/Cargo.toml` ne contient plus `axle_parser` ni `axle_lexer`.
- [ ] `grep -rn "tokenize\|axle_parser::parse" crates/axle_sema/` retourne 0.
- [ ] `nm target/release/libaxle_stdlib.a | grep "__axle_stdlib_"` retourne > 50 symboles.
- [ ] `cargo build -p axle_stdlib` échoue si on ajoute `native fn foo();` dans un `.axle`
      sans impl Rust.
- [ ] `cargo build -p axle_stdlib` échoue si on corrompt une signature
      Axle pour ne pas matcher sa Rust.
- [ ] Un programme user `fn main() { println("x"); }` compile, link et run
      sans erreur, et affiche `x`.
- [ ] Un programme user qui tente `fn println(x : i32) { }` refuse de parser.
- [ ] La metadata désérialisée de `axle.exe` liste exactement les fonctions
      présentes dans les `.axle` sources.

### C. Spec courte de `AxleString` (détail hors-périmètre, mais utile)

Format mémoire :

```
%AxleString = type { i8*, i64 }
            ↑ data  ↑ len (bytes)
```

Invariants :

- `data` points to UTF-8 encoded bytes.
- `len` is the byte length (not codepoint count).
- Le refcount/ownership est géré séparément par le runtime Axle, pas par la
  structure elle-même (cf. ownership passes du premier rapport §S4).
- `AxleString::from_rust(s)` leak une `Box<[u8]>` — le runtime est
  responsable de la libérer via `__axle_runtime_string_drop`.

Un `AxleString` passé en paramètre à une fonction native est **emprunté**
(le runtime reste propriétaire). Un `AxleString` retourné est **transféré**
(le runtime devient propriétaire, responsable de la libération).

### D. Spec courte de `AxleException`

```rust
#[repr(C)]
pub struct AxleException {
    pub kind: AxleString,        // "std/io::IOException"
    pub message: AxleString,     // message user-facing
    pub trace_handle: i64,       // 0 si pas de trace
}
```

À l'interception du `bool` retour d'une `native fn throws` qui retourne
`false`, le codegen émet :

```llvm
%exc_kind = extractvalue %AxleException %err, 0
; match sur %exc_kind pour router vers le catch handler approprié
```

Le dispatch des catch clauses est une feature runtime, hors périmètre de
cet audit (à spécifier dans la refonte Pass 5 Exception-check du premier
rapport).

### E. FAQ

**Q — Que se passe-t-il si je modifie un `.axle` de la stdlib ?**

A — `cargo build -p axle_stdlib` re-parse, re-typecheck, re-valide, puis
ré-émet les 3 artefacts. `cargo build -p axle_cli` détecte que les
artefacts ont changé (via `cargo:rerun-if-changed`) et rebuild `axle.exe`.
Total : 10-30 secondes après un petit changement.

**Q — Et si je fais `cargo build -p axle_cli` sans avoir buildé la stdlib
avant ?**

A — Le `build.rs` de `axle_cli` vérifie la présence des 3 artefacts dans
`target/axle_stdlib_compiled/`. Si absents : message d'erreur clair
demandant `cargo build -p axle_stdlib` d'abord. Alternative : ajouter à
`Cargo.toml` `axle_stdlib` comme dépendance implicite, ce qui forcerait
l'ordre. Mais mieux vaut un message clair qu'une deps implicite.

**Q — Comment tester une modification de la stdlib sans rebuilder
`axle.exe` à chaque fois ?**

A — Dans les tests, on peut charger la metadata depuis
`target/axle_stdlib_compiled/stdlib_meta.bin` directement, sans passer
par `include_bytes!`. C'est ce que font les tests de sema/codegen.

**Q — Est-ce que `axle.exe` peut fonctionner sans sa stdlib ?**

A — Non. La metadata est embarquée, c'est non-négociable. Un `axle.exe`
sans metadata ne peut même pas compiler `fn main() {}` parce qu'il ne
connaîtrait aucune fonction. Fait partie intégrante du design P1.

**Q — Comment supporter une stdlib "user" (extensions tierces) ?**

A — Hors périmètre de cet audit, mais l'architecture le permet : `axle_cli`
pourrait accepter un flag `--extra-stdlib path/to/custom.bc` qui ajoute
des modules supplémentaires à la metadata au runtime du process (pas
embarqués dans `axle.exe`). La structure `StdlibMetadata` accepte déjà
des modules additionnels, il suffit de fusionner au démarrage.

**Q — Peut-on avoir une stdlib purement Rust (sans `.axle`) ?**

A — Non. Un module stdlib = au moins un `.axle` pour les signatures. Si
un module n'a que des `native fn`, le `.axle` contient juste les
signatures sans body. Le `native/X.rs` correspondant contient les impls.

### F. Glossaire

| Terme                         | Définition                                                |
|-------------------------------|-----------------------------------------------------------|
| **Artefact précompilé**        | Un des 3 blobs (`.bc`, `.a`, `.bin`) produits par `axle_stdlib` build |
| **FFI mangling**               | Règle de transformation nom-Axle → symbole-Rust          |
| **Prélude**                    | Ensemble de fonctions/types stdlib auto-importés         |
| **`native fn`**                | Déclaration Axle sans body, backed par impl Rust         |
| **`#[axle_native]`**           | Macro Rust qui marque une fonction comme impl de `native fn` |
| **Out-param pattern**          | Convention : fn qui throws retourne `bool`, écrit la valeur dans `out: *mut T` |
| **`AxleString` / `AxleException`** | Types `#[repr(C)]` pour marshalling Axle ↔ Rust       |
| **Classe 1 / 2 / 3**           | Trois catégories de "builtins" selon §9                  |
| **`InternalRole`**             | Énum des fonctions lowered par le compilateur (spawn, concat, ...) |
| **Lowering**                   | Transformation d'une syntaxe spéciale AST en appel stdlib HIR |
| **Materializing**              | Extraire un blob embarqué (`.bc`, `.a`) dans un fichier temp pour le linker |

---

## Conclusion

L'état actuel de la stdlib Axle est **décoratif** : les `.axle` sont lus
mais leur contenu n'est jamais vérifié, les impls Rust n'exposent aucun
symbole utilisable, et le seul "builtin" qui marche (`println`) le fait
par un court-circuit hardcoded qui n'a rien à voir avec le fichier
`io.axle`. Aucun programme user réaliste ne peut appeler `file.readAll()`
sans produire un binaire cassé.

La refonte propose un modèle **"stdlib is a compiled artifact"** :

1. `cargo build -p axle_stdlib` fait **toute** la validation : lex, parse,
   typecheck, cohérence FFI, compatibilité de signatures, compilation en
   bitcode.
2. Si ça build, c'est **safe par construction**.
3. Les 3 artefacts produits sont embarqués dans `axle.exe`, qui devient
   autonome.
4. Les compilations user sont **10x plus rapides** (plus de re-parsing),
   **toujours correctes** (plus de symboles non-résolus), et **les
   signatures sont vraies** (plus de `(ptr, ptr) -> ptr`).
5. Le compilateur n'a **zéro connaissance hardcoded** de la stdlib :
   prélude, builtins, syntaxes spéciales — tout passe par la metadata.

Le plan de migration en 13 phases (§16) est incrémental : chaque phase
livre une valeur indépendante et peut être validée avant la suivante. La
timeline agrégée est d'environ 3 mois pour un dev solo, parallèlisable
avec les refontes sema/codegen des rapports 1 et 2.

Le résultat : **une stdlib que l'on peut utiliser en confiance, qui ne
crashe jamais en prod pour une raison liée à elle-même**. Si un user voit
une erreur, c'est dans son code — pas dans le passage de la stdlib.

---

*Document produit le 17 avril 2026 — audit stdlib et plan de refonte. À
consommer par Claude Code pour implémentation. Complémentaire aux rapports
`AXLE_SEMA_CODEGEN_REARCHITECTURE.md` et `AXLE_ARCHITECTURE_HIERARCHY.md`.*
