# 00 — SETUP & ARCHITECTURE

> **Audience** : agents Claude Code, contributeurs.
> **Rôle** : point d'entrée du repo. Définit le langage cible, le toolchain, la disposition des crates, les couches L1–L4, et les règles architecturales inviolables.

---

## 1. Identité du langage Axle

| Propriété | Valeur |
|-----------|--------|
| Extension | `.axle` |
| Paradigme | Impératif + OOP (classes, interfaces, héritage simple) + bas niveau optionnel |
| Inspirations | TypeScript (syntaxe), Java (OOP, exceptions, generics) |
| Mémoire | Stack/RAII par défaut, arena, refcount (`shared`), `malloc/free` manuel |
| Concurrence | `spawn` (thread pool, `Future<T>`) + `async/await` (state machine, `AsyncFuture<T>`) |
| Typage | Statique strict, types explicites sur signatures et fields |

La syntaxe canonique vit dans `tests/samples/` et est documentée en détail dans `specs/11-LANGUAGE-DESIGN.md`. Les autres docs renvoient à ce fichier — ne pas dupliquer la grammaire ici.

---

## 2. Toolchain

| Outil | Version | Usage |
|-------|---------|-------|
| Rust | stable (≥ 1.75) | Compilateur hôte |
| LLVM | 18 (`llvm18-1`) | Backend codegen via `inkwell` |
| `lld` | 18 | Linker (sous-process invoqué par `axle_codegen::binary`) |
| `cargo` | livré avec rustup | Build / test / clippy / fmt |

Variable d'environnement requise :

```bash
# Linux
export LLVM_SYS_181_PREFIX=/usr/lib/llvm-18
# macOS
export LLVM_SYS_181_PREFIX=$(brew --prefix llvm@18)
```

---

## 3. Dépendances (workspace)

Source de vérité : `Cargo.toml` à la racine. Résumé :

- **Backend** : `inkwell = "0.9"` (feature `llvm18-1`).
- **Lexer** : `logos = "0.14"`.
- **CLI / config** : `clap`, `serde`, `serde_json`, `colored`, `thiserror`, `tempfile`.
- **Bench / profiling** : `inferno`, `blondie` (Windows), `libc` (Unix), `windows-sys` (Windows).
- **Stdlib runtime** : `libc`, `crossbeam-channel`, `reqwest` (HTTP MVP, sans TLS).
- **Proc-macro** : `quote`, `syn`.
- **LSP** : `tower-lsp`, `tokio` (features minimales), `dashmap`, `ropey`, `tracing`.
- **Sérialisation** : `bincode`, `parking_lot`.

Pas de `ariadne`, pas de `once_cell`, pas de `num_cpus`. Le rendu de diagnostics utilise `axle_diagnostics` + `colored` ; les primitives stdlib utilisent `OnceLock` et `available_parallelism`.

Profils :
- `[profile.release]` : `opt-level = 3`, `lto = true`, `codegen-units = 1`, `panic = "abort"`, `strip = "symbols"` — appliqué au compilateur **et** à `libaxle_runtime.a` / `libaxle_stdlib.a`.
- `[profile.dev]` : `debug = "line-tables-only"`, `split-debuginfo = "unpacked"`. Les *deps* externes sont compilées à `opt-level = 1` sans debuginfo.

Lints workspace (refus dur) : `clippy::wildcard_enum_match_arm`, `clippy::match_wildcard_for_single_variants`, `unreachable_patterns`.

---

## 4. Structure du repository

```
axle/
├── .claude/
│   ├── docs/          # Ce dossier : 00-SETUP, 01-LEXER, … 09-MEMORY + specs/
│   ├── audit/         # Ledgers d'audit (sema_codegen_map, refonte/, maintenance/, failures/)
│   ├── roadmap/       # Open-work ledger (remaining.md, lsp-roadmap.md)
│   ├── rules/core.md  # Règles Rust + clean code (chargées par @reviewer)
│   └── agents/        # reviewer.md, coherence.md
│
├── crates/            # Voir §5
├── tests/
│   └── samples/
│       ├── compile_pass/      # .axle qui DOIVENT compiler
│       ├── compile_fail/      # .axle qui DOIVENT échouer (avec message attendu)
│       ├── pending_features/  # samples bloqués sur feature non landed
│       └── problems/          # repro minimaux
├── tools/             # Scripts (check_layers.sh, …)
├── Cargo.toml         # Workspace
└── Cargo.lock
```

**Règle absolue : un module compilateur = un crate.** Pas de mégamodule.

---

## 5. Crates

14 crates, organisés en 4 couches.

| Crate | Layer | Rôle |
|-------|-------|------|
| `axle_common` | L1 | `NodeId`, `AxleType` (re-export), constantes ABI, `VectorizeHint`, contrats partagés |
| `axle_diagnostics` | L1 | `Span`, `SourceId`, `SourceMap`, `Diagnostic`, `Severity`, `ErrorCode` |
| `axle_ast` | L1 | Nœuds AST + `AstVisitor` (voir 02-AST.md) |
| `axle_hir` | L1 | Nœuds HIR + `HirVisit` / `HirVisitMut` + `naming` + `stdlib_metadata` |
| `axle_lexer` | L2 | Tokenization via `logos` (voir 01-LEXER.md) |
| `axle_parser` | L2 | Recursive descent + Pratt → AST (voir 03-PARSER.md) |
| `axle_sema` | L2 | AST → HIR + walkers ownership / exception / type / escape (voir 04-SEMA.md) |
| `axle_codegen` | L3 | HIR → LLVM IR via `inkwell` + émission binaire via `lld` (voir 06-CODEGEN.md) |
| `axle_runtime` | L3 | `libaxle_runtime.a` : arena, refcount, mutex, exception, FFI |
| `axle_stdlib` | L3 | Stdlib `.axle` (modules sous `axle/`) + bitcode embarqué + FFI native |
| `axle_stdlib_macros` | L3 | Proc-macro `#[axle_native]` |
| `axle_cli` | L4 | `axle` exécutable (clap), orchestration du pipeline (voir 07-CLI-BUILD.md) |
| `axle_lsp` | L4 | Language Server Protocol (tower-lsp, voir specs/12-TOOLING-LSP.md) |
| `axle_bench` | L3 | Bibliothèque de benchmarking et profiling (perf counters, flamegraphs, blondie/inferno) |

> `axle_safety` / `axle_memory` / `axle_emit` ont été retirés : leurs responsabilités sont maintenant dans `axle_sema` (analyses HIR — voir `04-SEMA.md` §6.1 pour la note de retraite) et `axle_codegen::binary` (émission). Voir aussi `09-MEMORY.md` pour le modèle mémoire.

---

## 6. Pipeline de compilation

```
.axle source
   │
   ▼
[L2] axle_lexer        : &str → Vec<SpannedToken>
   │
   ▼
[L2] axle_parser       : Vec<SpannedToken> → Program (AST)
   │
   ▼
[L2] axle_sema         : &Program → HirProgram   (typing, ownership, exceptions, escape)
   │
   ▼
[L3] axle_codegen      : &HirProgram → object file → exécutable (lld subprocess)
                         linke libaxle_runtime.a + libaxle_stdlib.a
```

Toute la pipeline est orchestrée par `axle_cli::pipeline`. Les exceptions, strings, generics ne sont **pas** des phases distinctes : ce sont des `HirExprKind` / `HirStmtKind` consommés par `axle_codegen::hir_codegen::*`.

---

## 7. Règles architecturales (R-01 … R-08)

### R-01 — Zéro dépendance circulaire entre crates

`tools/check_layers.sh` valide ceci en CI. Les `Cargo.toml` ne mentionnent que des crates de couche ≤ leur couche.

### R-02 — Les crates L2 sont des fonctions pures

Pas d'I/O disque/réseau, pas d'état global mutable, pas de `std::process::exit`. Les diagnostics sont retournés, pas imprimés.

### R-03 — Source unique pour les types partagés

`Span`, `SourceId`, `Diagnostic` → `axle_diagnostics`. `NodeId`, constantes ABI → `axle_common`. `AxleType` → `axle_ast`. `HirProgram` → `axle_hir`. Pas de dupli.

### R-04 — Noms ABI dans `axle_common::abi`

Tous les symboles runtime (`__axle_malloc`, `__axle_print`, `__axle_spawn`, `__axle_future_get`, `axle_runtime_init`, …) sont des `pub const &str` dans `axle_common::abi`. Jamais de littéraux hand-typed côté codegen ou runtime.

### R-05 — `IR → binaire` reste dans `axle_codegen::binary`

`axle_cli` orchestre, ne shell-exécute pas `llc` / `lld` directement. L'API publique est `Compiler::compile_hir_to_binary(&hir, &out_path)`.

### R-06 — `axle_codegen` ne dépend que de `axle_common` + `axle_hir`

Jamais de `axle_ast`, `axle_sema`, `axle_parser`, `axle_lexer` dans le `Cargo.toml` de codegen. La phase consomme exclusivement HIR.

### R-07 — Layer declaration obligatoire dans chaque `lib.rs`

```rust
//! Layer: L2 — Analysis
//! Depends on: axle_common, axle_diagnostics, axle_ast, axle_lexer
```

### R-08 — `axle_runtime` est lié, pas dépendu

`axle_runtime` produit `libaxle_runtime.a`. Aucun crate compilateur ne le déclare en `[dependencies]` Cargo. Le binaire utilisateur le link via `axle_codegen::binary` (path résolu au build du compilateur, embarqué via `cargo:rustc-env`).

### Centralisation des chaînes

| Type | Localisation |
|------|--------------|
| Messages d'erreur codegen | `axle_codegen::error::msg::*` |
| Messages d'erreur sema | factories nommées `SemanticError::*` |
| Constantes ABI | `axle_common::abi::*` |
| Labels LLVM (`"entry"`, `"then"`, …) | `axle_codegen::labels::*` |

Aucun `format!(` multi-ligne au site de diagnostic — `grep` doit retourner zéro résultat.

---

## 8. Règles de qualité de code

Voir `.claude/rules/core.md` pour le détail. Résumé non-négociable :

- Pas de `panic!()` / `unwrap()` / `expect()` hors tests sans justification commentée.
- Toute fonction de phase retourne `Result<T, Vec<…Error>>` avec un enum d'erreurs **typé spécifique à la phase** (pas de `Box<dyn Error>` ni de god-`CompileError`).
- Toutes les erreurs portent un `Span` et un message actionnable.
- Newtypes pour les IDs (`NodeId(u32)`, jamais `u32` nu).
- `match` exhaustifs (les lints workspace l'imposent).
- Fonctions ≤ 40 lignes, imbrication ≤ 3, single responsibility.
- Tout bloc `unsafe` documenté avec `// SAFETY: …`.

---

## 9. Build / test / lint

```bash
# Build
cargo build --workspace
cargo build -p axle_lexer            # un seul crate
cargo build --release                # release profile

# Tests
cargo test --workspace
cargo test -p axle_sema -- --nocapture
cargo test test_parse_function_decl -- --exact

# Quality gate (CI-équivalent)
cargo build --workspace
cargo test --workspace
cargo clippy --workspace -- -D warnings
cargo fmt --check
```

`tools/check_layers.sh` valide R-01/R-06 en lisant les `Cargo.toml`.

---

## 10. CI/CD

`.github/workflows/ci.yml` exécute, sur chaque push / PR :

1. `cargo build --workspace`
2. `cargo test --workspace`
3. `cargo clippy --workspace -- -D warnings`
4. `cargo fmt --check`
5. Smoke test : `cargo run -p axle_cli -- build tests/samples/compile_pass/hello.axle -o /tmp/hello && /tmp/hello`

LLVM 18 est installé via `apt` (Linux runner).

---

## 11. Critères de validation

- [ ] `cargo build --workspace` : zéro erreur.
- [ ] `cargo test --workspace` : tous les suites passent.
- [ ] `cargo clippy --workspace -- -D warnings` : zéro warning.
- [ ] `cargo fmt --check` : conforme.
- [ ] Chaque `lib.rs` porte un layer-comment.
- [ ] `tools/check_layers.sh` passe.
- [ ] `axle_common/src/abi.rs` est l'unique source des constantes ABI.
- [ ] Émission binaire dans `axle_codegen::binary`, jamais dans `axle_cli`.

---

**Syntaxe de référence** : `tests/samples/`.
**Suite** → [01-LEXER.md](01-LEXER.md).
