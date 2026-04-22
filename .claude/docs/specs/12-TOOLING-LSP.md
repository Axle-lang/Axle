# AXLE LSP — SPÉCIFICATION COMPLÈTE D'IMPLÉMENTATION

> **Version** : 1.0 — avril 2026
> **Statut** : spec d'implémentation complète, destinée à être consommée par un agent de codage pour construire le module LSP Axle de bout en bout.
> **Pré-requis** : audit V3.1 appliqué (sections Partie VI LSP-readiness terminées). Sans V3.1 → retour arrière coûteux.
> **Effort estimé total** : 7-10 semaines full-time pour la version complète (MVP en 5 semaines).
> **Produit final** : crate `axle_lsp`, binary autonome `axle-lsp`, extension VSCode `vscode-axle` qui le consomme.

---

## TABLE DES MATIÈRES

**Partie I — Contexte et fondations**

1. [Vue d'ensemble — ce qu'on construit](#1-vue-densemble)
2. [Les 4 problèmes fondamentaux d'un LSP](#2-4-problemes)
3. [Ce que V3.1 a préparé](#3-v31-prepare)
4. [Architecture cible](#4-architecture)
5. [Décisions de design et rationale](#5-decisions)

**Partie II — Fondation : la base de données salsa**

6. [Le framework salsa — rappel](#6-salsa-rappel)
7. [Le database `AxleDb` — schema complet](#7-axledb)
8. [Les queries — catalogue exhaustif](#8-queries)
9. [Inputs et outputs — sérialisation](#9-inputs-outputs)
10. [Invalidation et re-computation](#10-invalidation)

**Partie III — Le serveur LSP : infrastructure**

11. [Choix du framework : tower-lsp](#11-tower-lsp)
12. [Entry point et main loop](#12-entry-point)
13. [Lifecycle : initialize → shutdown](#13-lifecycle)
14. [Le dispatcher de requêtes](#14-dispatcher)
15. [Gestion des fichiers ouverts](#15-open-files)
16. [Text synchronization](#16-text-sync)

**Partie IV — Les features du LSP**

17. [Publish diagnostics](#17-diagnostics)
18. [Hover — afficher le type au survol](#18-hover)
19. [Goto-definition](#19-goto-def)
20. [Find references](#20-find-refs)
21. [Completion — la plus complexe](#21-completion)
22. [Document symbols (outline)](#22-document-symbols)
23. [Workspace symbols](#23-workspace-symbols)
24. [Signature help](#24-signature-help)
25. [Formatting](#25-formatting)
26. [Rename](#26-rename)
27. [Code actions (quick fixes)](#27-code-actions)
28. [Inlay hints](#28-inlay-hints)
29. [Semantic tokens (coloration sémantique)](#29-semantic-tokens)

**Partie V — Extension VSCode**

30. [Structure de l'extension](#30-vscode-struct)
31. [Grammaire TextMate pour la coloration](#31-textmate)
32. [Snippets et completions statiques](#32-snippets)
33. [Publication sur le marketplace](#33-publication)

**Partie VI — Tests et qualité**

34. [Tests unitaires des queries](#34-tests-unit)
35. [Tests d'intégration LSP](#35-tests-integration)
36. [Benchmarks et budgets de latence](#36-benchmarks)
37. [Robustesse : crash recovery, memory leaks](#37-robustness)

**Partie VII — Déploiement et maintenance**

38. [Installation utilisateur](#38-installation)
39. [Logging, telemetry, error reporting](#39-logging)
40. [Mise à jour et versioning](#40-versioning)

**Partie VIII — Planning**

41. [Les 5 phases d'implémentation](#41-phases)
42. [Checklist finale](#42-checklist)

---

# Partie I — Contexte et fondations

<a id="1-vue-densemble"></a>

## 1. Vue d'ensemble — ce qu'on construit

### 1.1. Objectif fonctionnel

Permettre à un utilisateur d'Axle de **bénéficier dans son IDE** des fonctionnalités que les utilisateurs de Rust / TypeScript / Go attendent : erreurs en temps réel, auto-completion, go-to-definition, hover sur les types, rename, et plus.

### 1.2. Ce qui doit marcher après la spec

```
Utilisateur ouvre VSCode sur un .axle
    │
    ▼
Extension vscode-axle démarre axle-lsp (binary séparé)
    │
    ▼
axle-lsp établit une session LSP via stdin/stdout
    │
    ▼
Pour chaque action :
  - ouvrir fichier     → didOpen    → diagnostics publiés en < 500 ms
  - taper un caractère → didChange  → re-diagnostics en < 300 ms (debouncé)
  - hover              → hover      → réponse en < 100 ms
  - Ctrl+clic          → definition → réponse en < 200 ms
  - Ctrl+Space         → completion → réponse en < 150 ms
  - F2                 → rename     → workspace edits préparés en < 500 ms
  - Ctrl+Shift+F       → references → réponse en < 300 ms
  - Ctrl+.             → code action → suggestions en < 200 ms
```

### 1.3. Ce qu'on ne construit pas

- **Pas de formatting complet** avant la Phase 4 (peut être déféré)
- **Pas de semantic rename qui passe par le filesystem** — le LSP ne crée pas de fichiers
- **Pas de refactoring complexe** (extract function, inline variable) — viennent après
- **Pas de debug adapter** — c'est l'objet de `AXLE_DEBUGGER_SPEC.md`
- **Pas de package manager integration** — pas encore de PM

### 1.4. Scope par priorité

**P0 — bloquant** (Phase 1-2) :
- Diagnostics
- Hover
- Goto-definition
- Completion
- Document symbols

**P1 — essentiel** (Phase 3) :
- Find references
- Rename
- Signature help

**P2 — confort** (Phase 4) :
- Inlay hints
- Code actions (quick fixes)
- Semantic tokens
- Workspace symbols

**P3 — optionnel** (plus tard) :
- Formatting
- Refactorings avancés
- Call hierarchy
- Type hierarchy

---

<a id="2-4-problemes"></a>

## 2. Les 4 problèmes fondamentaux d'un LSP

Chacun a une solution architecturale. Les comprendre est essentiel avant d'implémenter.

### 2.1. Problème 1 — L'incrémentalité

Un LSP reçoit des deltas (« à la ligne 42, remplacer 3 chars par `xyz` »). Le compilateur Axle est batch : il reçoit un `AstProgram` entier, produit un `HirProgram` entier.

**Si on recompile tout à chaque frappe** : 500 ms sur 10k lignes, inacceptable.

**Solution** : framework de query incrémentale (`salsa`). On déclare les queries comme fonctions pures (`parse`, `hir`, `diagnostics`), salsa cache les résultats et invalide seulement les queries dépendantes d'inputs modifiés.

Exemple : user tape dans `main.axle`. Seul `source_text(main_axle)` change. Salsa invalide `parse(main_axle)` et `hir(main_axle)`, mais **pas** `hir(utils_axle)`, `parse(stdlib)`, etc. Gros gain.

### 2.2. Problème 2 — Le code incomplet

```axle
fn main() {
    let user = us|       // curseur ici
}
```

Le parser classique échoue → pas d'AST → pas de HIR → aucune info pour hover/completion.

**Solution** : error recovery (V3.1 L-01) + tolérance aux nœuds `Error` (V3.1 L-02). Le parser produit toujours un AST ; la moitié incomplète est marquée `Error` mais la moitié valide est utilisable.

### 2.3. Problème 3 — Latence sub-seconde

- Completion : doit répondre en < 100-150 ms
- Hover : < 100-200 ms
- Goto-def : < 200-300 ms
- Diagnostics : < 500 ms (avec debouncing)

**Solution** : indexes pré-calculés (`SpanIndex`, `SymbolIndex`, `ReferenceIndex` — V3.1 L-03/04/05) + caching salsa + cancellation pour éviter les requêtes fantômes (V3.1 L-09).

### 2.4. Problème 4 — Les index de lookup inverse

Pour hover il faut `(offset, file) → HirNode`. Pour find-references il faut `Definition → [Usage spans]`. Le pipeline classique est direction-unique (AST → HIR → LLVM) : pas de lookup inverse naturel.

**Solution** : construire les indexes **après** sema, en un seul walk du HIR. V3.1 les prépare.

---

<a id="3-v31-prepare"></a>

## 3. Ce que V3.1 a préparé

Récap des 9 chantiers de V3.1 et leur usage dans le LSP :

| V3.1 | Prépare | Utilisation LSP |
|------|---------|------------------|
| L-01 parser recovery | `ParseResult { program, errors }` | Chaque `didOpen` / `didChange` appelle `parse` sans jamais échouer |
| L-02 tolérance Error | `AnalysisOutput` avec HIR partiel | Hover / completion marchent même avec des trous |
| L-03 SpanIndex | `(offset, file) → HirNodeRef` | Hover, goto-def lookup |
| L-04 SymbolIndex | `GlobalSymbolIndex` + `scope_at` | Completion candidates |
| L-05 ReferenceIndex | `Definition → [Usage]` | Find references, rename |
| L-06 salsa-ready | `Arc<...>` partout, queries pures | Cache incrémentale |
| L-07 unsaved code | `SourceMap::upsert_file`, versioning | Source of truth = éditeur, pas disque |
| L-08 text sync rope | `TextBuffer` avec `apply_edits` | Deltas efficaces |
| L-09 cancellation | `CancellationToken`, `analyze_cancellable` | Stop d'analyses obsolètes |

**Règle** : si une chose est listée « préparée par V3.1 », la spec LSP l'utilise sans le réimplémenter. Si V3.1 n'a pas été appliqué, **appliquer d'abord**.

---

<a id="4-architecture"></a>

## 4. Architecture cible

### 4.1. Le diagramme complet

```
┌────────────────────────────────────────────────────────────────┐
│                           VSCode                               │
│  ┌────────────────────────────────────────────────────────┐   │
│  │ Extension vscode-axle                                   │   │
│  │  - grammaire TextMate (coloration)                      │   │
│  │  - démarre le LSP server                                │   │
│  │  - transmet les events DAP-bound (si debugger actif)    │   │
│  └─────────────────────┬──────────────────────────────────┘   │
└────────────────────────┼────────────────────────────────────────┘
                         │ JSON-RPC via stdio
                         ▼
┌────────────────────────────────────────────────────────────────┐
│                        axle-lsp binary                         │
│  ┌──────────────────────────────────────────────────────┐     │
│  │ LSP Server (tower-lsp)                                │     │
│  │  - routes requests vers les handlers                  │     │
│  │  - gère la session (initialize/shutdown)              │     │
│  └──────────────────────┬───────────────────────────────┘     │
│                         │                                      │
│  ┌──────────────────────▼───────────────────────────────┐     │
│  │ Feature handlers                                       │     │
│  │  ├── diagnostics.rs   ├── hover.rs                    │     │
│  │  ├── completion.rs    ├── goto_definition.rs          │     │
│  │  ├── find_references.rs ├── rename.rs                 │     │
│  │  ├── document_symbols.rs ├── signature_help.rs        │     │
│  │  ├── inlay_hints.rs   ├── code_action.rs              │     │
│  │  ├── semantic_tokens.rs ├── workspace_symbols.rs      │     │
│  │  └── formatting.rs                                     │     │
│  └──────────────────────┬───────────────────────────────┘     │
│                         │ appels de queries                    │
│  ┌──────────────────────▼───────────────────────────────┐     │
│  │ AxleDb (salsa database)                               │     │
│  │  - source_text(file) input                            │     │
│  │  - parse(file) query                                  │     │
│  │  - hir(file) query                                    │     │
│  │  - span_index(file) query                             │     │
│  │  - symbol_index() query                               │     │
│  │  - diagnostics(file) query                            │     │
│  │  - crate_graph() query                                │     │
│  └──────────────────────┬───────────────────────────────┘     │
│                         │ appelle les functions pures          │
│  ┌──────────────────────▼───────────────────────────────┐     │
│  │ Compiler crates (V3.1)                                │     │
│  │   axle_parser::parse(src) → ParseResult               │     │
│  │   axle_sema::analyze(ast, meta) → AnalysisOutput       │     │
│  │   axle_hir::index::* (SpanIndex, SymbolIndex, …)       │     │
│  └──────────────────────────────────────────────────────┘     │
│                                                                │
│  ┌───────────────────────────────────────────────────────┐    │
│  │ Text sync + file tracking                              │    │
│  │  - TextBuffer<Rope> par fichier ouvert                 │    │
│  │  - SourceMap mis à jour via upsert_file                │    │
│  │  - DashMap<Url, Arc<TextBuffer>> concurrent            │    │
│  └───────────────────────────────────────────────────────┘    │
└────────────────────────────────────────────────────────────────┘
```

### 4.2. Structure de fichiers du crate

```
crates/axle_lsp/
├── Cargo.toml
├── src/
│   ├── main.rs                    # binary entry, init logger, start tower-lsp
│   ├── lib.rs                     # re-exports publics pour tests
│   ├── server.rs                  # AxleLanguageServer struct + tower-lsp impl
│   │
│   ├── db/
│   │   ├── mod.rs                 # AxleDb salsa database
│   │   ├── queries.rs             # query signatures
│   │   ├── inputs.rs              # input setters (source_text, crate_graph, …)
│   │   └── implementations.rs     # query bodies
│   │
│   ├── file_tracker.rs            # DashMap<Url, Arc<TextBuffer>>
│   ├── text_sync.rs               # didOpen, didChange, didSave, didClose
│   ├── conversions.rs             # LSP types ↔ Axle types (Position, Range, Uri, …)
│   │
│   ├── handlers/
│   │   ├── mod.rs
│   │   ├── diagnostics.rs
│   │   ├── hover.rs
│   │   ├── goto_definition.rs
│   │   ├── find_references.rs
│   │   ├── completion.rs
│   │   ├── document_symbols.rs
│   │   ├── workspace_symbols.rs
│   │   ├── signature_help.rs
│   │   ├── rename.rs
│   │   ├── code_action.rs
│   │   ├── inlay_hints.rs
│   │   ├── semantic_tokens.rs
│   │   └── formatting.rs
│   │
│   ├── cancellation.rs            # ties tower-lsp cancel to salsa cancel
│   ├── config.rs                  # user settings (initializationOptions)
│   └── logging.rs                 # tracing subscriber config
│
└── tests/
    ├── integration_basic.rs
    ├── integration_diagnostics.rs
    ├── integration_completion.rs
    ├── integration_hover.rs
    ├── integration_rename.rs
    └── common/                    # shared test fixtures
        ├── mod.rs
        └── mock_client.rs
```

### 4.3. Dépendances

```toml
# axle_lsp/Cargo.toml
[package]
name = "axle_lsp"
version = "0.1.0"
edition = "2021"

[[bin]]
name = "axle-lsp"
path = "src/main.rs"

[dependencies]
# LSP framework
tower-lsp = "0.20"
tokio = { version = "1.35", features = ["full"] }

# Salsa for incremental computation
salsa = "0.17"

# Async, concurrent data structures
dashmap = "5.5"
parking_lot = "0.12"

# Text handling
ropey = "1.6"

# Logging
tracing = "0.1"
tracing-subscriber = { version = "0.3", features = ["env-filter"] }

# Error handling
anyhow = "1"
thiserror = "1"

# Serialization
serde = { version = "1", features = ["derive"] }
serde_json = "1"

# Axle compiler crates
axle_common  = { path = "../axle_common", features = ["rope"] }
axle_ast     = { path = "../axle_ast" }
axle_parser  = { path = "../axle_parser" }
axle_hir     = { path = "../axle_hir" }
axle_sema    = { path = "../axle_sema" }
axle_stdlib  = { path = "../axle_stdlib" }

[dev-dependencies]
tempfile = "3"
lsp-types = "0.94"                 # utile pour construire des requests côté test
```

---

<a id="5-decisions"></a>

## 5. Décisions de design et rationale

Ces 12 décisions sont **bloquantes** pour tout choix ultérieur. Les figer dès le début évite les refactors.

### D-01 : Framework — tower-lsp, pas autre chose

**Décision** : utiliser `tower-lsp` comme framework LSP.

**Pourquoi** :
- Standard de facto pour Rust (rust-analyzer utilise une version customisée, mais le public package qu'il faut pour un jeune projet c'est tower-lsp)
- Intégration tokio native
- Mature, maintenu
- Les types LSP (`lsp-types`) sont déjà exposés

**Alternatives rejetées** : `lsp-server` (plus bas niveau, plus de boilerplate), écrire from scratch (6× plus de code).

### D-02 : Framework incrémental — salsa 0.17, pas 0.18

**Décision** : utiliser `salsa 0.17` (avec macros `#[salsa::query_group]`).

**Pourquoi** :
- API stable, bien documentée
- Rust-analyzer l'a utilisée jusqu'à récemment
- Beaucoup de ressources/tutoriels

**Note** : salsa 2.x (branche "salsa-2022") est la nouvelle direction mais instable. À évaluer plus tard pour migration.

### D-03 : Un seul binary `axle-lsp`

**Décision** : le LSP est un binary séparé, pas une lib appelée par axle-cli.

**Pourquoi** :
- Isolation : si axle-lsp crash, axle-cli n'est pas affecté
- VSCode peut le redémarrer sans toucher au reste
- L'extension VSCode spawn juste `axle-lsp`, simple

### D-04 : Communication stdio, pas TCP

**Décision** : tower-lsp en mode stdio.

**Pourquoi** :
- VSCode préfère stdio par défaut
- Pas de config réseau
- TCP peut être ajouté plus tard comme option

### D-05 : File tracking via `DashMap<Url, Arc<TextBuffer>>`

**Décision** : un `DashMap` concurrent indexé par l'URL LSP.

**Pourquoi** :
- Accès concurrent natif sans `Mutex` global
- L'URL (`lsp_types::Url`) est l'identifiant canonique de LSP
- `Arc<TextBuffer>` permet le sharing avec salsa sans lock

### D-06 : Path ↔ SourceId conversion tardive

**Décision** : la conversion `Url → SourceId` se fait dans salsa, pas dans le handler.

**Pourquoi** :
- Les handlers travaillent en coordonnées LSP (Url, Position)
- La conversion vers Axle (SourceId, ByteOffset) est dans les queries
- Permet de changer la représentation interne sans toucher aux handlers

### D-07 : Queries salsa granulaires par fichier, pas par fonction

**Décision** : `hir(file_id)`, pas `hir(function_id)`.

**Pourquoi** :
- Simple à implémenter, bonne granularité pour 90 % des cas
- Une query par fonction = metadata salsa énorme, overhead
- Si granularité plus fine nécessaire pour perf : Phase 5+, pas avant

### D-08 : Debouncing côté client via tower-lsp, pas côté serveur

**Décision** : pas de debouncing custom côté server. Cancellation suffit.

**Pourquoi** :
- L'utilisateur tape 5 fois → 5 `didChange` → 5 analyses démarrées → les 4 premières sont cancellées dès que la 5ᵉ commence
- Avec salsa + cancellation, c'est déjà quasi-optimal
- Simpler que de coder un timer

### D-09 : Diagnostics publiés en push, pas en pull

**Décision** : utiliser `publishDiagnostics` en event, pas `textDocument/diagnostic` en request.

**Pourquoi** :
- Modèle historique, supporté par tous les clients
- Plus simple à implémenter côté server
- `textDocument/diagnostic` (pull) est plus récent et pas universellement supporté

### D-10 : Logs dans `stderr`, jamais dans `stdout`

**Décision** : tous les logs via `tracing` vers stderr. Stdout est strictement réservé à JSON-RPC.

**Pourquoi** :
- Si un `println!` traîne dans le code, il corrompt le protocole LSP
- Stderr est lu par VSCode pour afficher dans le canal "Output"
- Règle absolue : **jamais `println`, toujours `tracing::info!`**

### D-11 : Logger ignore-case insensitive — file-level, pas env var

**Décision** : le log level est configurable via `initializationOptions`, pas `RUST_LOG`.

**Pourquoi** :
- L'utilisateur VSCode configure dans `settings.json`, pas dans un `.env`
- L'env var reste disponible en debug dev

### D-12 : Tout le code asynchrone, même les handlers CPU-bound

**Décision** : tous les handlers sont `async fn`, les computations lourdes vont dans `spawn_blocking`.

**Pourquoi** :
- tower-lsp impose `async`
- Une analyse de 200 ms bloquerait le main loop tower-lsp → plus aucun autre request traité
- `tokio::task::spawn_blocking` pour les appels `db.hir(...)` assure qu'on ne gèle pas le reactor

---

# Partie II — Fondation : la base de données salsa

<a id="6-salsa-rappel"></a>

## 6. Le framework salsa — rappel

### 6.1. Le modèle

Salsa transforme un ensemble de fonctions pures en un graphe de computation **incrémental**. Tu déclares :
- **Inputs** : des valeurs réglées par le caller (`db.set_source_text(file, text)`)
- **Queries** : des fonctions pures qui prennent des inputs/autres queries et produisent un résultat

Salsa :
- Cache automatiquement les résultats
- Track les dépendances
- Invalide les queries dépendantes d'un input modifié
- Détecte quand un résultat intermédiaire n'a pas changé (via `Eq`) → short-circuit les recomputations

### 6.2. Les 3 types de "query"

**`#[salsa::input]`** : valeur poussée par le caller, pas calculée.
```rust
#[salsa::input]
fn source_text(&self, file: FileId) -> Arc<String>;
```

**Query classique** : fonction pure cachée.
```rust
fn parse(&self, file: FileId) -> Arc<AstProgram>;
```

**`#[salsa::tracked]`** / `#[salsa::memoized]` : memoisation (salsa 0.17 syntax varie).

### 6.3. Révisions

Salsa fonctionne avec des **révisions** : chaque `set_*` incrémente un compteur global. Une query refuse de répondre si elle est déjà exécutée à cette révision (cache valide), sinon elle recalcule.

### 6.4. Cancellation built-in

Salsa supporte la cancellation via `salsa::Cancelled`. Si un input change pendant qu'une query tourne, salsa peut propager une cancellation qui fait que la query return `Err(Cancelled)`.

**Combinaison avec notre `CancellationToken` de V3.1** : les deux systèmes cohabitent. Salsa cancelle quand les inputs changent ; notre token cancelle quand le LSP reçoit une requête plus récente du même type.

### 6.5. Limites et pièges

- **`Eq` obligatoire** sur les outputs pour short-circuit. Implementer `PartialEq` naïvement sur un gros HIR est coûteux.
- **Pas de mutation de inputs dans une query** : les queries sont pures, la mutation se fait via `db.set_*()` hors query.
- **Monothreading par défaut** : plusieurs queries en parallèle demandent plusieurs `db.snapshot()`.

---

<a id="7-axledb"></a>

## 7. Le database `AxleDb` — schema complet

### 7.1. Le trait principal

```rust
// crates/axle_lsp/src/db/mod.rs
use salsa::Database;
use std::sync::Arc;

#[salsa::database(AxleStorage)]
pub struct AxleDb {
    storage: salsa::Storage<AxleDb>,
}

impl Database for AxleDb {}
impl salsa::ParallelDatabase for AxleDb {
    fn snapshot(&self) -> salsa::Snapshot<Self> {
        salsa::Snapshot::new(AxleDb {
            storage: self.storage.snapshot(),
        })
    }
}

impl AxleDb {
    pub fn new() -> Self {
        let mut db = Self { storage: salsa::Storage::default() };
        // Initialize with empty inputs
        db.set_crate_graph(Arc::new(CrateGraph::default()));
        db.set_stdlib_metadata(axle_stdlib::stdlib_metadata());
        db
    }
}

#[salsa::query_group(AxleStorage)]
pub trait AxleDatabase: Database {
    // === INPUTS ===
    #[salsa::input]
    fn source_text(&self, file: FileId) -> Arc<String>;

    #[salsa::input]
    fn file_path(&self, file: FileId) -> Arc<PathBuf>;

    #[salsa::input]
    fn crate_graph(&self) -> Arc<CrateGraph>;

    #[salsa::input]
    fn stdlib_metadata(&self) -> Arc<StdlibMetadata>;

    #[salsa::input]
    fn open_files(&self) -> Arc<Vec<FileId>>;

    // === QUERIES ===

    // Parsing
    fn parse(&self, file: FileId) -> Arc<axle_parser::ParseResult>;

    // Sema
    fn analysis(&self, file: FileId) -> Arc<axle_sema::AnalysisOutput>;

    // Indexes — extraits de analysis()
    fn hir(&self, file: FileId) -> Arc<HirProgram>;
    fn span_index(&self, file: FileId) -> Arc<SpanIndex>;
    fn symbol_index(&self, file: FileId) -> Arc<GlobalSymbolIndex>;
    fn reference_index(&self, file: FileId) -> Arc<ReferenceIndex>;

    // Diagnostics
    fn diagnostics(&self, file: FileId) -> Arc<Vec<Diagnostic>>;

    // Workspace-wide queries (plus coûteux)
    fn workspace_symbols(&self) -> Arc<Vec<Symbol>>;

    // Project structure
    fn all_source_files(&self) -> Arc<Vec<FileId>>;
}
```

### 7.2. `FileId`

```rust
// crates/axle_lsp/src/db/mod.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileId(pub u32);
```

Distinct de `SourceId` (qui est une convention interne à `axle_common`). La conversion `FileId ↔ SourceId` se fait au moment où on construit le `AstProgram` ou on interprète un `Span`.

### 7.3. `CrateGraph`

```rust
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CrateGraph {
    /// Fichiers avec leurs dépendances (imports)
    pub dependencies: HashMap<FileId, Vec<FileId>>,
    /// Fichiers qui sont des entry points (main)
    pub entries: Vec<FileId>,
}
```

Alimenté par le LSP quand il scanne le workspace (plus tard — au début, un seul fichier).

### 7.4. Mapping FileId ↔ Url

Le LSP reçoit des `Url`. Il faut les convertir en `FileId` cohérent.

```rust
// crates/axle_lsp/src/file_tracker.rs
use dashmap::DashMap;
use lsp_types::Url;

pub struct FileTracker {
    by_url: DashMap<Url, FileId>,
    by_id: DashMap<FileId, Url>,
    next: parking_lot::Mutex<u32>,
}

impl FileTracker {
    pub fn get_or_create(&self, url: &Url) -> FileId {
        if let Some(id) = self.by_url.get(url) { return *id; }
        let mut next = self.next.lock();
        let id = FileId(*next);
        *next += 1;
        self.by_url.insert(url.clone(), id);
        self.by_id.insert(id, url.clone());
        id
    }

    pub fn url_for(&self, id: FileId) -> Option<Url> {
        self.by_id.get(&id).map(|r| r.clone())
    }
}
```

---

<a id="8-queries"></a>

## 8. Les queries — catalogue exhaustif

### 8.1. `parse(file)` → `Arc<ParseResult>`

```rust
fn parse(db: &dyn AxleDatabase, file: FileId) -> Arc<axle_parser::ParseResult> {
    let text = db.source_text(file);
    // V3.1 L-06 : axle_parser::parse accepte Arc<String>
    Arc::new(axle_parser::parse(
        SourceId(file.0),
        text.as_ref(),
    ))
}
```

**Invalidation** : dès que `source_text(file)` change. C'est la query la plus "chaude".

**Coût** : ~20-50 ms pour un fichier de 1000 lignes.

### 8.2. `analysis(file)` → `Arc<AnalysisOutput>`

```rust
fn analysis(db: &dyn AxleDatabase, file: FileId) -> Arc<axle_sema::AnalysisOutput> {
    let parse_result = db.parse(file);
    let ast = Arc::new(parse_result.program.clone());  // TODO : éviter le clone
    let meta = db.stdlib_metadata();
    let output = axle_sema::analyze(ast, meta);
    Arc::new(output)
}
```

**Invalidation** : si le `parse` a changé **structurellement** (pas juste en espaces/commentaires, si l'AST compare égal, salsa short-circuit).

**Coût** : ~100-300 ms pour un fichier de 1000 lignes.

**Optimisation future** : éviter le clone de l'AST — faire en sorte que `axle_sema::analyze` prenne `Arc<ParseResult>`.

### 8.3. Les sous-queries

Les extractions depuis `analysis` sont des queries simples, chacune ayant son cache propre :

```rust
fn hir(db: &dyn AxleDatabase, file: FileId) -> Arc<HirProgram> {
    Arc::new(db.analysis(file).program.clone())
}

fn span_index(db: &dyn AxleDatabase, file: FileId) -> Arc<SpanIndex> {
    db.analysis(file).span_indexes.get(&SourceId(file.0)).cloned().map(Arc::new).unwrap_or_default()
}

fn symbol_index(db: &dyn AxleDatabase, file: FileId) -> Arc<GlobalSymbolIndex> {
    Arc::new(db.analysis(file).global_symbols.clone())
}

fn reference_index(db: &dyn AxleDatabase, file: FileId) -> Arc<ReferenceIndex> {
    // À rajouter dans AnalysisOutput
    Arc::new(db.analysis(file).reference_index.clone())
}

fn diagnostics(db: &dyn AxleDatabase, file: FileId) -> Arc<Vec<Diagnostic>> {
    let parse = db.parse(file);
    let analysis = db.analysis(file);
    let mut diags = Vec::new();
    for e in &parse.errors { diags.push(parse_error_to_diag(e)); }
    for e in &analysis.errors { diags.push(semantic_error_to_diag(e)); }
    Arc::new(diags)
}
```

### 8.4. `workspace_symbols()` → `Arc<Vec<Symbol>>`

Agrège tous les `symbol_index(file)` de tous les fichiers ouverts.

```rust
fn workspace_symbols(db: &dyn AxleDatabase) -> Arc<Vec<Symbol>> {
    let all = db.all_source_files();
    let mut out = Vec::new();
    for file in all.iter() {
        let idx = db.symbol_index(*file);
        for sym in idx.iter_all() {
            out.push(sym.clone());
        }
    }
    Arc::new(out)
}
```

**Invalidation** : si n'importe quel fichier du workspace change.

**Coût** : O(N × M) où N = fichiers, M = symboles par fichier. Acceptable jusqu'à ~100 fichiers.

### 8.5. Comment les queries s'enchaînent

```
source_text(main) change
    │
    ├──► parse(main) invalide
    │       │
    │       ├──► (nouvel AST différent) → analysis(main) invalide
    │       │       │
    │       │       ├──► hir(main)           invalide → recalculé
    │       │       ├──► span_index(main)    invalide → recalculé
    │       │       ├──► symbol_index(main)  invalide → recalculé
    │       │       ├──► reference_index(main) invalide → recalculé
    │       │       └──► diagnostics(main)   invalide → recalculé
    │       │
    │       └──► (même AST, juste espaces) → analysis(main) short-circuit
    │                   │
    │                   └──► toutes les sous-queries reviennent du cache
    │
    └──► parse(other_file) pas invalide → cache hit

    workspace_symbols() invalide (parce que symbol_index(main) peut changer)
```

### 8.6. Test critique : short-circuit

```rust
#[test]
fn modifying_comment_doesnt_invalidate_hir() {
    let mut db = AxleDb::new();
    let file = FileId(0);

    db.set_source_text(file, Arc::new("fn f() { let x = 1; }".into()));
    let hir1 = db.hir(file);

    // Change un commentaire, AST structurellement identique
    db.set_source_text(file, Arc::new("fn f() { /* nouveau */ let x = 1; }".into()));
    let hir2 = db.hir(file);

    // Arc::ptr_eq : les deux pointent vers la même allocation → salsa a short-circuit
    // (si axle_parser ignore les commentaires côté AST, ce qui est le cas)
    assert!(Arc::ptr_eq(&hir1, &hir2));
}
```

---

<a id="9-inputs-outputs"></a>

## 9. Inputs et outputs — sérialisation

### 9.1. Inputs — setters

```rust
// crates/axle_lsp/src/db/inputs.rs
impl AxleDb {
    pub fn update_file(&mut self, file: FileId, text: Arc<String>, path: Arc<PathBuf>) {
        self.set_source_text(file, text);
        self.set_file_path(file, path);

        // Mettre à jour la liste des fichiers si nouveau
        let mut all = self.all_source_files();
        if !all.contains(&file) {
            let mut new_list = (*all).clone();
            new_list.push(file);
            self.set_all_source_files(Arc::new(new_list));
        }
    }

    pub fn remove_file(&mut self, file: FileId) {
        // On ne peut pas "supprimer" un input salsa, mais on peut le marquer vide
        self.set_source_text(file, Arc::new(String::new()));
        let all = self.all_source_files();
        let new_list: Vec<_> = all.iter().filter(|f| **f != file).copied().collect();
        self.set_all_source_files(Arc::new(new_list));
    }
}
```

### 9.2. Outputs — `Eq` pour short-circuit

Pour que salsa détecte qu'un output n'a pas changé, les types output doivent implémenter `PartialEq`. Pour les gros types comme `HirProgram`, c'est potentiellement coûteux.

**Stratégie** :
- Pour `ParseResult` : `PartialEq` standard (dérivé). Coût acceptable.
- Pour `HirProgram` : `PartialEq` par structure. Si c'est lent, utiliser un hash cryptographique comme proxy :

```rust
#[derive(Debug, Clone)]
pub struct HirProgram {
    // ... fields ...
    /// Hash stable calculé une fois à la fin du build. Utilisé par PartialEq pour short-circuit.
    content_hash: u64,
}

impl PartialEq for HirProgram {
    fn eq(&self, other: &Self) -> bool {
        self.content_hash == other.content_hash
    }
}
impl Eq for HirProgram {}
```

Le hash est calculé par `HirProgramBuilder::finalize()` via `DefaultHasher`. O(N) une fois, O(1) à chaque comparaison.

**Risque** : hash collision. Pour des programmes user de taille normale, négligeable. Pour de la paranoïa, utiliser `blake3` (plus lent mais cryptographiquement safe).

### 9.3. Pipelines de petite granularité

Quand la comparaison complète d'un HIR est trop lente, on peut découper :

```rust
fn function_signature(db: &dyn AxleDatabase, fn_id: FunctionId) -> Arc<FunctionSig> {
    let hir = db.hir(fn_id.file);
    Arc::new(hir.function(fn_id.local).signature())
}
```

Pour l'instant, inutile — on reste sur une granularité "par fichier".

---

<a id="10-invalidation"></a>

## 10. Invalidation et re-computation

### 10.1. Les trois types d'invalidation

**Type A — Input changé directement**
`db.set_source_text(file, new_text)` → toutes les queries qui dépendent de `source_text(file)` sont marquées dirty.

**Type B — Query dépendante invalidée**
`parse(file)` dépend de `source_text(file)`. Si le 2ᵉ change, `parse(file)` est dirty.

**Type C — Short-circuit**
`analysis(file)` dépend de `parse(file)`. Si `parse` est invalidée mais retourne un `ParseResult` égal à l'ancien (par `PartialEq`), alors `analysis` **ne se re-exécute pas** — salsa renvoie le cache.

### 10.2. Le cycle de vie d'une requête

```
T0 : utilisateur tape 'x' → didChange envoyé
T1 : text_sync applique le delta dans la Rope
T2 : text_sync appelle db.set_source_text(file, new_arc_string)
     salsa enregistre une nouvelle révision R5, marque source_text(file) dirty
T3 : aucune query n'est immédiatement re-exécutée
T4 : timer debounce (non — pas de debounce, cf. D-08)
T5 : handler diagnostics appelle db.diagnostics(file)
     salsa voit que diagnostics depend de parse, qui depend de source_text
     source_text a changé → parse se réexécute
     nouvel AST, compare avec ancien → structurellement différent → analysis se réexécute
     nouvel AnalysisOutput → diagnostics dérive
T6 : handler publie les diagnostics via publish_diagnostics
```

### 10.3. Concurrent queries

Plusieurs requêtes LSP peuvent arriver en parallèle (hover + completion sur deux positions). Salsa permet de `snapshot` la database et de lancer des queries sur des snapshots en parallèle.

```rust
impl AxleLanguageServer {
    async fn handle_hover(&self, params: HoverParams) -> Result<Option<Hover>> {
        let db = self.db.read();  // RwLock
        let snapshot = db.snapshot();  // salsa::Snapshot<AxleDb>

        tokio::task::spawn_blocking(move || {
            // Utilise snapshot librement, c'est thread-safe
            let hover = features::hover::compute(&snapshot, params);
            Ok(hover)
        }).await?
    }
}
```

### 10.4. Cancellation

Salsa peut détecter qu'un input a changé pendant qu'une query tournait sur un snapshot ancien. Elle **cancelle** la query courante, ce qui provoque un `Cancelled` propagé.

Côté LSP :
```rust
match salsa_result {
    Ok(v) => Ok(Some(v)),
    Err(Cancelled) => Err(LspError::Cancelled),
}
```

Et on ne publie rien — la nouvelle requête, en cours, finira.

---

# Partie III — Le serveur LSP : infrastructure

<a id="11-tower-lsp"></a>

## 11. Choix du framework : tower-lsp

### 11.1. Ce que tower-lsp fournit

- Serialize/deserialize automatique des messages JSON-RPC
- Types LSP strongly-typed (via `lsp-types`)
- Async-native, intégration tokio
- Trait `LanguageServer` avec des méthodes par event :
  ```rust
  #[async_trait]
  impl LanguageServer for AxleLanguageServer {
      async fn initialize(&self, params: InitializeParams) -> jsonrpc::Result<InitializeResult> { ... }
      async fn initialized(&self, _: InitializedParams) { ... }
      async fn shutdown(&self) -> jsonrpc::Result<()> { ... }
      async fn did_open(&self, params: DidOpenTextDocumentParams) { ... }
      async fn did_change(&self, params: DidChangeTextDocumentParams) { ... }
      async fn hover(&self, params: HoverParams) -> jsonrpc::Result<Option<Hover>> { ... }
      async fn completion(&self, params: CompletionParams) -> jsonrpc::Result<Option<CompletionResponse>> { ... }
      // ... etc
  }
  ```

### 11.2. La Client side

Pour envoyer des notifications vers le client (publish diagnostics), tower-lsp fournit un `Client` :

```rust
pub struct AxleLanguageServer {
    client: tower_lsp::Client,
    // ...
}

impl AxleLanguageServer {
    async fn publish_file_diagnostics(&self, uri: Url, diags: Vec<Diagnostic>) {
        self.client.publish_diagnostics(uri, diags, None).await;
    }
}
```

### 11.3. Limites de tower-lsp

- Pas de cancellation native (doit être câblée à la main)
- Pas de progress reports ergonomique — feasible mais boilerplate
- Certains events récents du spec LSP (semantic tokens `textDocument/semanticTokens/full`) demandent de la custom plumbing

---

<a id="12-entry-point"></a>

## 12. Entry point et main loop

```rust
// crates/axle_lsp/src/main.rs
use tower_lsp::{LspService, Server};
use tracing_subscriber::{fmt, EnvFilter};

#[tokio::main]
async fn main() {
    // Init du logger vers stderr, JAMAIS stdout (cf. D-10)
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(EnvFilter::from_default_env())
        .with_target(false)
        .without_time()
        .init();

    tracing::info!("axle-lsp starting version {}", env!("CARGO_PKG_VERSION"));

    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();

    let (service, socket) = LspService::build(|client| {
        axle_lsp::AxleLanguageServer::new(client)
    })
    .custom_method("axle/ping", axle_lsp::AxleLanguageServer::ping)
    .finish();

    Server::new(stdin, stdout, socket).serve(service).await;

    tracing::info!("axle-lsp shutting down");
}
```

**Note** : la méthode custom `axle/ping` permet de tester la connexion depuis la CLI (debugging).

---

<a id="13-lifecycle"></a>

## 13. Lifecycle : initialize → shutdown

### 13.1. Les 4 phases

1. **Initialization** : client envoie `initialize`, serveur annonce ses capabilities
2. **Initialized** : client envoie `initialized`, serveur peut commencer à publier
3. **Running** : flot normal de requêtes/notifications
4. **Shutdown** : client envoie `shutdown` puis `exit`

### 13.2. initialize

```rust
async fn initialize(&self, params: InitializeParams) -> jsonrpc::Result<InitializeResult> {
    tracing::info!("initialize: client = {:?}", params.client_info);

    // Extraire les user settings
    if let Some(opts) = params.initialization_options {
        if let Ok(config) = serde_json::from_value::<Config>(opts) {
            *self.config.write() = config;
        }
    }

    // Déterminer le workspace root
    if let Some(folders) = params.workspace_folders {
        if let Some(root) = folders.first() {
            self.set_workspace_root(root.uri.clone()).await;
        }
    } else if let Some(uri) = params.root_uri {
        self.set_workspace_root(uri).await;
    }

    Ok(InitializeResult {
        server_info: Some(ServerInfo {
            name: "axle-lsp".into(),
            version: Some(env!("CARGO_PKG_VERSION").into()),
        }),
        capabilities: self.capabilities(),
    })
}

fn capabilities(&self) -> ServerCapabilities {
    ServerCapabilities {
        text_document_sync: Some(TextDocumentSyncCapability::Options(
            TextDocumentSyncOptions {
                open_close: Some(true),
                change: Some(TextDocumentSyncKind::INCREMENTAL),
                save: Some(TextDocumentSyncSaveOptions::SaveOptions(SaveOptions {
                    include_text: Some(false),
                })),
                ..Default::default()
            }
        )),
        hover_provider: Some(HoverProviderCapability::Simple(true)),
        completion_provider: Some(CompletionOptions {
            resolve_provider: Some(false),
            trigger_characters: Some(vec![".".into(), ":".into(), "(".into()]),
            ..Default::default()
        }),
        signature_help_provider: Some(SignatureHelpOptions {
            trigger_characters: Some(vec!["(".into(), ",".into()]),
            retrigger_characters: Some(vec![",".into()]),
            ..Default::default()
        }),
        definition_provider: Some(OneOf::Left(true)),
        references_provider: Some(OneOf::Left(true)),
        document_symbol_provider: Some(OneOf::Left(true)),
        workspace_symbol_provider: Some(OneOf::Left(true)),
        code_action_provider: Some(CodeActionProviderCapability::Options(
            CodeActionOptions {
                code_action_kinds: Some(vec![
                    CodeActionKind::QUICKFIX,
                    CodeActionKind::REFACTOR,
                ]),
                ..Default::default()
            }
        )),
        rename_provider: Some(OneOf::Left(true)),
        inlay_hint_provider: Some(OneOf::Left(true)),
        semantic_tokens_provider: Some(
            SemanticTokensServerCapabilities::SemanticTokensOptions(
                SemanticTokensOptions {
                    legend: self.semantic_tokens_legend(),
                    full: Some(SemanticTokensFullOptions::Bool(true)),
                    range: Some(true),
                    ..Default::default()
                }
            )
        ),
        document_formatting_provider: Some(OneOf::Left(false)),  // Phase 4+
        ..Default::default()
    }
}
```

### 13.3. initialized

```rust
async fn initialized(&self, _: InitializedParams) {
    tracing::info!("initialized — scanning workspace");
    self.scan_workspace().await;
}

async fn scan_workspace(&self) {
    // Si workspace root est set, scanner récursivement les .axle files
    if let Some(root) = self.workspace_root.read().clone() {
        let path = root.to_file_path().ok();
        if let Some(p) = path {
            self.scan_directory(&p).await;
        }
    }
}
```

### 13.4. shutdown

```rust
async fn shutdown(&self) -> jsonrpc::Result<()> {
    tracing::info!("shutdown requested");
    // Annuler toutes les analyses en cours
    self.cancel_all_pending();
    Ok(())
}
```

---

<a id="14-dispatcher"></a>

## 14. Le dispatcher de requêtes

### 14.1. Pattern général

Chaque méthode `LanguageServer` (hover, completion, …) suit le même pattern :

```rust
async fn hover(&self, params: HoverParams) -> jsonrpc::Result<Option<Hover>> {
    let uri = params.text_document_position_params.text_document.uri.clone();
    let position = params.text_document_position_params.position;

    // 1. Identifier le fichier
    let file = self.file_tracker.get_or_create(&uri);

    // 2. Cancel token pour cette requête
    let (cancel, set_on_cancel) = self.make_cancel_token();

    // 3. Snapshot salsa + spawn_blocking
    let db = self.db.read().snapshot();
    let result = tokio::task::spawn_blocking(move || {
        handlers::hover::compute(&db, file, position, cancel)
    }).await;

    // 4. Cleanup + response
    set_on_cancel();
    match result {
        Ok(Ok(hover)) => Ok(hover),
        Ok(Err(e)) => {
            tracing::error!("hover error: {:?}", e);
            Ok(None)
        }
        Err(join_err) => {
            tracing::error!("hover task panicked: {:?}", join_err);
            Ok(None)
        }
    }
}
```

### 14.2. Principe de découplage

**Le handler dans le trait `LanguageServer`** :
- Parse les params LSP
- Identifie le fichier
- Delegate à une fonction pure dans `handlers/`

**Les fonctions dans `handlers/`** :
- Prennent `&AxleDb`, les coordonnées
- Appellent les queries salsa
- Retournent un type LSP

Séparation nette pour tester les handlers sans démarrer un serveur LSP.

### 14.3. Le cancel token custom

Pour permettre de cancel une requête spécifique quand une nouvelle du même type arrive :

```rust
// crates/axle_lsp/src/cancellation.rs
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Default)]
pub struct RequestCancelToken {
    cancelled: Arc<AtomicBool>,
}

impl RequestCancelToken {
    pub fn cancel(&self) { self.cancelled.store(true, Ordering::Release); }
    pub fn is_cancelled(&self) -> bool { self.cancelled.load(Ordering::Acquire) }
    pub fn salsa_token(&self) -> axle_sema::CancellationToken {
        axle_sema::CancellationToken::from_arc(self.cancelled.clone())
    }
}
```

Dans le server, on maintient un registre `(request_kind, uri) → RequestCancelToken` :
```rust
pub struct AxleLanguageServer {
    cancel_tokens: DashMap<(RequestKind, Url), RequestCancelToken>,
    // ...
}

enum RequestKind { Hover, Completion, Diagnostics, References, /* ... */ }
```

Quand une nouvelle requête arrive, on cancel la précédente du même type+uri.

---

<a id="15-open-files"></a>

## 15. Gestion des fichiers ouverts

### 15.1. Le file tracker

```rust
// crates/axle_lsp/src/file_tracker.rs
use axle_common::text_buffer::TextBuffer;

pub struct OpenFile {
    pub buffer: TextBuffer,
    pub version: i32,            // fourni par LSP, pas notre version interne
    pub last_published_diagnostics_version: Option<i32>,
}

pub struct FileTracker {
    pub by_url: DashMap<Url, FileId>,
    pub by_id: DashMap<FileId, Url>,
    pub open: DashMap<FileId, parking_lot::Mutex<OpenFile>>,
    next: parking_lot::Mutex<u32>,
}

impl FileTracker {
    pub fn on_open(&self, uri: Url, version: i32, text: String) -> FileId {
        let id = self.get_or_create(&uri);
        let buffer = TextBuffer::new(&text);
        self.open.insert(id, parking_lot::Mutex::new(OpenFile {
            buffer,
            version,
            last_published_diagnostics_version: None,
        }));
        id
    }

    pub fn on_change(&self, uri: &Url, version: i32, changes: &[TextDocumentContentChangeEvent]) -> Option<(FileId, Arc<String>)> {
        let id = *self.by_url.get(uri)?;
        let open = self.open.get(&id)?;
        let mut file = open.lock();
        file.version = version;

        // Appliquer les deltas sur la Rope
        for change in changes {
            match &change.range {
                Some(range) => {
                    let edit = convert_lsp_range_to_edit(range, &change.text);
                    file.buffer.apply_edit(edit);
                }
                None => {
                    // Full sync (pas notre cas en INCREMENTAL, mais on gère)
                    file.buffer = TextBuffer::new(&change.text);
                }
            }
        }

        Some((id, file.buffer.as_arc_string()))
    }

    pub fn on_close(&self, uri: &Url) -> Option<FileId> {
        let id = *self.by_url.get(uri)?;
        self.open.remove(&id);
        Some(id)
    }

    pub fn buffer(&self, id: FileId) -> Option<Arc<TextBuffer>> {
        self.open.get(&id).map(|m| {
            let guard = m.lock();
            Arc::new(guard.buffer.clone())
        })
    }
}
```

### 15.2. Coordination avec salsa

Chaque event (`didOpen`, `didChange`, `didSave`, `didClose`) :
1. Met à jour le `FileTracker`
2. Met à jour la salsa database via `db.set_source_text(file, new_text)`
3. Déclenche (optionnellement) une re-computation des diagnostics

---

<a id="16-text-sync"></a>

## 16. Text synchronization

### 16.1. didOpen

```rust
async fn did_open(&self, params: DidOpenTextDocumentParams) {
    let uri = params.text_document.uri.clone();
    let version = params.text_document.version;
    let text = params.text_document.text;

    let file_id = self.file_tracker.on_open(uri.clone(), version, text.clone());

    // Update db
    {
        let mut db = self.db.write();
        db.update_file(
            file_id,
            Arc::new(text),
            Arc::new(uri.to_file_path().unwrap_or_default()),
        );
    }

    // Trigger diagnostics
    self.publish_diagnostics_for(uri, file_id).await;
}
```

### 16.2. didChange

```rust
async fn did_change(&self, params: DidChangeTextDocumentParams) {
    let uri = params.text_document.uri.clone();
    let version = params.text_document.version;

    let result = self.file_tracker.on_change(&uri, version, &params.content_changes);
    let Some((file_id, new_text)) = result else {
        tracing::warn!("didChange on unknown file {}", uri);
        return;
    };

    // Cancel the previous diagnostics computation for this file
    self.cancel_request(RequestKind::Diagnostics, &uri);

    // Update db
    {
        let mut db = self.db.write();
        db.set_source_text(file_id, new_text);
    }

    // Trigger diagnostics
    self.publish_diagnostics_for(uri, file_id).await;
}
```

### 16.3. didSave

```rust
async fn did_save(&self, params: DidSaveTextDocumentParams) {
    // Rien à faire de spécial — la version in-memory est la source de vérité
    tracing::debug!("didSave: {}", params.text_document.uri);
}
```

### 16.4. didClose

```rust
async fn did_close(&self, params: DidCloseTextDocumentParams) {
    let uri = params.text_document.uri;
    if let Some(file_id) = self.file_tracker.on_close(&uri) {
        // Clear diagnostics
        self.client.publish_diagnostics(uri, vec![], None).await;
        // Optionnel : decrémenter usage pour potentielle garbage-collection de la db
    }
}
```

### 16.5. Applying incremental changes

LSP envoie un `TextDocumentContentChangeEvent` qui peut être :
- `full` : texte entier remplacé
- `incremental` : range + nouveau texte

Conversion LSP Range → TextEdit :
```rust
// crates/axle_lsp/src/conversions.rs
use lsp_types::Range;

pub fn convert_lsp_range_to_edit(range: &Range, text: &str) -> axle_common::text_buffer::TextEdit {
    axle_common::text_buffer::TextEdit {
        start: axle_common::text_buffer::Position {
            line: range.start.line,
            character: range.start.character,
        },
        end: axle_common::text_buffer::Position {
            line: range.end.line,
            character: range.end.character,
        },
        text: text.to_string(),
    }
}
```

### 16.6. Gestion des line endings

LSP utilise UTF-16 offsets pour `Position.character`, pas UTF-8 bytes. Pour un caractère non-ASCII (ex: emoji, accents), il faut convertir.

`ropey` supporte ça via `char_to_utf16_cu`. Le module `text_buffer` doit exposer :

```rust
impl TextBuffer {
    pub fn position_to_offset_utf16(&self, p: Position) -> usize {
        let line_start = self.rope.line_to_char(p.line as usize);
        let line = self.rope.line(p.line as usize);
        let mut utf16_count = 0;
        for (char_idx, ch) in line.chars().enumerate() {
            if utf16_count >= p.character as usize { return line_start + char_idx; }
            utf16_count += ch.len_utf16();
        }
        line_start + line.len_chars()
    }
}
```

**Règle** : toujours utiliser les fonctions `*_utf16` quand on parle à un client LSP. Jamais l'inverse.

---

# Partie IV — Les features du LSP

<a id="17-diagnostics"></a>

## 17. Publish diagnostics

### 17.1. Principe

Quand un fichier est modifié, on recalcule les erreurs de parse + sema, on les convertit en format LSP, on les publie au client.

### 17.2. Implémentation

```rust
// crates/axle_lsp/src/handlers/diagnostics.rs
use lsp_types::{Diagnostic, DiagnosticSeverity, NumberOrString, Range};

pub fn compute(
    db: &AxleDb,
    file_tracker: &FileTracker,
    file: FileId,
) -> Vec<Diagnostic> {
    let diags = db.diagnostics(file);
    let buffer = file_tracker.buffer(file);

    diags.iter().filter_map(|d| {
        let buf = buffer.as_ref()?;
        let range = span_to_range(buf, d.span);
        Some(Diagnostic {
            range,
            severity: Some(severity_to_lsp(d.severity)),
            code: Some(NumberOrString::String(d.code.to_string())),
            source: Some("axle".into()),
            message: d.message.clone(),
            related_information: diagnostic_related(file_tracker, d),
            tags: None,
            code_description: None,
            data: None,
        })
    }).collect()
}

fn severity_to_lsp(s: axle_sema::Severity) -> DiagnosticSeverity {
    match s {
        axle_sema::Severity::Error => DiagnosticSeverity::ERROR,
        axle_sema::Severity::Warning => DiagnosticSeverity::WARNING,
        axle_sema::Severity::Info => DiagnosticSeverity::INFORMATION,
        axle_sema::Severity::Hint => DiagnosticSeverity::HINT,
    }
}
```

### 17.3. Publication

```rust
impl AxleLanguageServer {
    pub async fn publish_diagnostics_for(&self, uri: Url, file: FileId) {
        let db_snapshot = self.db.read().snapshot();
        let file_tracker = self.file_tracker.clone();

        let diagnostics = tokio::task::spawn_blocking(move || {
            handlers::diagnostics::compute(&db_snapshot, &file_tracker, file)
        }).await.unwrap_or_default();

        let version = self.file_tracker.open.get(&file).map(|m| m.lock().version);
        self.client.publish_diagnostics(uri, diagnostics, version).await;
    }
}
```

### 17.4. Cas spéciaux

- **Fichier avec uniquement des erreurs parser** : l'AST est troué mais les erreurs sont là. On les publie.
- **Fichier 100% OK** : publier `vec![]` pour que VSCode enlève les squigglies précédents.
- **Erreurs avec related info** : pour "undefined variable `foo`", si un nom similaire existe, ajouter `related_information` qui pointe vers lui.

### 17.5. Tests

```rust
#[test]
fn undefined_var_produces_error_diagnostic() {
    let src = "fn f() : void { let x = unknown; }";
    let diags = compute_diagnostics_for(src);
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0].severity, Some(DiagnosticSeverity::ERROR));
    assert!(diags[0].message.contains("unknown"));
}

#[test]
fn empty_file_has_no_diagnostics() {
    let diags = compute_diagnostics_for("");
    assert!(diags.is_empty());
}

#[test]
fn parser_error_and_sema_error_both_published() {
    let src = "fn f() : void { let x = ; let y = nope; }";
    let diags = compute_diagnostics_for(src);
    assert!(diags.len() >= 2);
}
```

---

<a id="18-hover"></a>

## 18. Hover — afficher le type au survol

### 18.1. Principe

Le LSP doit :
1. Convertir `(line, character)` → offset
2. Lookup `HirNodeRef` via `SpanIndex`
3. Extraire type, signature, doc depuis le HIR
4. Formater en Markdown

### 18.2. Implémentation

```rust
// crates/axle_lsp/src/handlers/hover.rs
use lsp_types::{Hover, HoverContents, MarkupContent, MarkupKind, Position};

pub fn compute(
    db: &AxleDb,
    file_tracker: &FileTracker,
    file: FileId,
    position: Position,
) -> Option<Hover> {
    let buffer = file_tracker.buffer(file)?;
    let offset = buffer.position_to_offset_utf16(convert_position(position)) as u32;

    let span_index = db.span_index(file);
    let node_ref = span_index.node_at(SourceId(file.0), offset)?;
    let hir = db.hir(file);
    let node = hir.resolve_node(node_ref)?;

    let (markdown, node_span) = render_hover(&hir, node)?;

    Some(Hover {
        contents: HoverContents::Markup(MarkupContent {
            kind: MarkupKind::Markdown,
            value: markdown,
        }),
        range: Some(span_to_range(&buffer, node_span)),
    })
}

fn render_hover(hir: &HirProgram, node: HirNode) -> Option<(String, Span)> {
    match node {
        HirNode::Expr(e) => {
            let md = format!("```axle\n{}\n```", render_hir_type(&e.ty, hir));
            Some((md, e.span))
        }
        HirNode::Parameter(p) => {
            let md = format!("```axle\nparam {}: {}\n```", p.name, render_hir_type(&p.ty, hir));
            Some((md, p.span))
        }
        HirNode::Local(l) => {
            let md = format!("```axle\nlet {}: {}\n```", l.name, render_hir_type(&l.ty, hir));
            Some((md, l.span))
        }
        HirNode::Function(f) => {
            let md = format!("```axle\n{}\n```", render_function_signature(f, hir));
            Some((md, f.span))
        }
        HirNode::TypeDef(def) => {
            let md = format!("```axle\n{}\n```", render_type_def(def, hir));
            Some((md, def.span()))
        }
        HirNode::Field(f) => {
            let md = format!("```axle\nfield {}: {}\n```", f.name, render_hir_type(&f.ty, hir));
            Some((md, f.span))
        }
        _ => None,
    }
}
```

### 18.3. Render helpers

```rust
fn render_hir_type(ty: &HirType, hir: &HirProgram) -> String {
    match ty {
        HirType::I8 => "i8".into(),
        HirType::I32 => "i32".into(),
        HirType::I64 => "i64".into(),
        HirType::F32 => "f32".into(),
        HirType::F64 => "f64".into(),
        HirType::Bool => "bool".into(),
        HirType::Char => "char".into(),
        HirType::String => "string".into(),
        HirType::Unit => "void".into(),
        HirType::HeapOwned(inner) => render_hir_type(inner, hir),
        HirType::HeapShared(inner) => format!("shared<{}>", render_hir_type(inner, hir)),
        HirType::Borrow(inner) => format!("&{}", render_hir_type(inner, hir)),
        HirType::ArenaRef(inner, _) => format!("arena<{}>", render_hir_type(inner, hir)),
        HirType::Nullable(inner) => format!("{}?", render_hir_type(inner, hir)),
        HirType::User(id) => hir.type_def(*id).name().into(),
        HirType::Tuple(elems) => {
            let parts: Vec<_> = elems.iter().map(|e| render_hir_type(e, hir)).collect();
            format!("({})", parts.join(", "))
        }
        _ => format!("{:?}", ty),
    }
}

fn render_function_signature(f: &HirFunction, hir: &HirProgram) -> String {
    let params: Vec<_> = f.params.iter().map(|p| {
        format!("{}: {}", p.name, render_hir_type(&p.ty, hir))
    }).collect();
    let ret = render_hir_type(&f.return_type, hir);
    format!("fn {}({}) : {}", f.name, params.join(", "), ret)
}
```

### 18.4. Tests

```rust
#[test]
fn hover_on_local_shows_type() {
    let src = "fn f() : void {\n    let x = 42;\n    x;\n}";
    let hover = hover_at(src, Position { line: 2, character: 4 });
    let content = extract_markdown(&hover.unwrap());
    assert!(content.contains("i32"));
}
```

---

<a id="19-goto-def"></a>

## 19. Goto-definition

### 19.1. Implémentation

```rust
// crates/axle_lsp/src/handlers/goto_definition.rs
use lsp_types::{GotoDefinitionResponse, Location};

pub fn compute(
    db: &AxleDb,
    file_tracker: &FileTracker,
    file: FileId,
    position: Position,
) -> Option<GotoDefinitionResponse> {
    let buffer = file_tracker.buffer(file)?;
    let offset = buffer.position_to_offset_utf16(convert_position(position)) as u32;
    let span_index = db.span_index(file);
    let node_ref = span_index.node_at(SourceId(file.0), offset)?;
    let hir = db.hir(file);

    let def_node_ref = resolve_to_definition(&hir, node_ref)?;
    let def_span = definition_span(&hir, def_node_ref)?;

    let def_fid = FileId(def_span.source.0);
    let def_uri = file_tracker.url_for(def_fid)?;
    let def_buffer = file_tracker.buffer(def_fid)?;
    let range = span_to_range(&def_buffer, def_span);

    Some(GotoDefinitionResponse::Scalar(Location { uri: def_uri, range }))
}

fn resolve_to_definition(hir: &HirProgram, usage: HirNodeRef) -> Option<HirNodeRef> {
    match usage {
        HirNodeRef::Expr { owner, node } => {
            let body = hir.owner_body(owner)?;
            let expr = walk_to_find_expr(body, node)?;
            match &expr.kind {
                HirExprKind::Local(id) => Some(HirNodeRef::Local { owner, local: *id }),
                HirExprKind::Param(id) => Some(HirNodeRef::Parameter { owner, param: *id }),
                HirExprKind::Call { target: HirCallTarget::Function(id), .. } => {
                    Some(HirNodeRef::Function(*id))
                }
                HirExprKind::Call { target: HirCallTarget::Method { class, method }, .. } => {
                    Some(HirNodeRef::Method { class: *class, method: *method })
                }
                HirExprKind::Field { origin, index, .. } => {
                    Some(HirNodeRef::Field { ty: *origin, index: *index })
                }
                _ => None,
            }
        }
        other => Some(other),   // Déjà une déclaration
    }
}

fn definition_span(hir: &HirProgram, node: HirNodeRef) -> Option<Span> {
    match node {
        HirNodeRef::Function(id) => Some(hir.function(id).span),
        HirNodeRef::TypeDef(id) => Some(hir.type_def(id).span()),
        HirNodeRef::Lambda(id) => Some(hir.lambda(id).span),
        HirNodeRef::Local { owner, local } => {
            hir.function_or_lambda(owner)?.locals.iter().find(|l| l.id == local).map(|l| l.span)
        }
        HirNodeRef::Parameter { owner, param } => {
            hir.function_or_lambda(owner)?.params.iter().find(|p| p.id == param).map(|p| p.span)
        }
        HirNodeRef::Field { ty, index } => {
            if let HirTypeDef::Class { fields, .. } | HirTypeDef::Struct { fields, .. } = hir.type_def(ty) {
                fields.get(index as usize).map(|f| f.span)
            } else { None }
        }
        HirNodeRef::Method { class, method } => {
            if let HirTypeDef::Class { methods, .. } = hir.type_def(class) {
                methods.get(method as usize).map(|id| hir.function(*id).span)
            } else { None }
        }
        _ => None,
    }
}
```

### 19.2. Multi-fichiers et stdlib

Pour goto-def vers stdlib : les fichiers stdlib doivent être chargés dans la db au startup. Voir §13.3 (scan_workspace) — étendu pour inclure le stdlib path.

### 19.3. Tests

```rust
#[test]
fn goto_def_local_variable() {
    let src = "fn f() : void {\n    let x = 1;\n    x;\n}";
    let response = goto_def_at(src, Position { line: 2, character: 4 });
    let Location { range, .. } = extract_location(response.unwrap());
    assert_eq!(range.start.line, 1);
}

#[test]
fn goto_def_top_level_function() {
    let src = "fn add(a: i32, b: i32) : i32 { return a + b; }\nfn main() : void { add(1, 2); }";
    let response = goto_def_at(src, Position { line: 1, character: 20 });
    let Location { range, .. } = extract_location(response.unwrap());
    assert_eq!(range.start.line, 0);
}
```

---

<a id="20-find-refs"></a>

## 20. Find references

### 20.1. Implémentation

```rust
// crates/axle_lsp/src/handlers/find_references.rs
use lsp_types::Location;

pub fn compute(
    db: &AxleDb,
    file_tracker: &FileTracker,
    file: FileId,
    position: Position,
    include_declaration: bool,
) -> Vec<Location> {
    let buffer = match file_tracker.buffer(file) { Some(b) => b, None => return Vec::new() };
    let offset = buffer.position_to_offset_utf16(convert_position(position)) as u32;
    let span_index = db.span_index(file);
    let Some(node_ref) = span_index.node_at(SourceId(file.0), offset) else { return Vec::new(); };
    let hir = db.hir(file);
    let Some(def_ref) = resolve_to_definition(&hir, node_ref) else { return Vec::new(); };

    let all_files = db.all_source_files();
    let mut locations = Vec::new();

    for &fid in all_files.iter() {
        let ref_index = db.reference_index(fid);
        let Some(fbuf) = file_tracker.buffer(fid) else { continue; };
        let Some(furi) = file_tracker.url_for(fid) else { continue; };

        for usage in ref_index.references_to(def_ref) {
            locations.push(Location {
                uri: furi.clone(),
                range: span_to_range(&fbuf, usage.span),
            });
        }
    }

    if include_declaration {
        if let Some(def_span) = definition_span(&hir, def_ref) {
            let fid = FileId(def_span.source.0);
            if let (Some(fbuf), Some(furi)) = (file_tracker.buffer(fid), file_tracker.url_for(fid)) {
                locations.push(Location { uri: furi, range: span_to_range(&fbuf, def_span) });
            }
        }
    }

    locations
}
```

### 20.2. Performance

O(F × 1) par fichier ouvert. Acceptable jusqu'à ~100 fichiers.

### 20.3. Tests

```rust
#[test]
fn find_refs_returns_all_usages() {
    let src = "fn f() : void {\n    let x = 1;\n    let y = x;\n    let z = x + 1;\n}";
    let refs = find_refs_at(src, Position { line: 1, character: 8 }, false);
    assert_eq!(refs.len(), 2);
}
```

---

<a id="21-completion"></a>

## 21. Completion — la plus complexe

### 21.1. Les 5 contextes

1. **Expression** — au milieu d'une expression après Ctrl+Space. Suggérer locals, params, fonctions, types.
2. **Members** — après `obj.`. Suggérer fields + méthodes.
3. **Imports** — dans une `import`. Suggérer les modules stdlib.
4. **Types** — dans une annotation de type. Suggérer les types.
5. **Keywords** — dans un contexte où un keyword est attendu.

### 21.2. Détection du contexte

```rust
// crates/axle_lsp/src/handlers/completion.rs
use lsp_types::{CompletionItem, CompletionItemKind, CompletionParams, CompletionContext as LspContext};

pub fn compute(
    db: &AxleDb,
    file_tracker: &FileTracker,
    file: FileId,
    params: &CompletionParams,
) -> Vec<CompletionItem> {
    let position = params.text_document_position.position;
    let Some(buffer) = file_tracker.buffer(file) else { return Vec::new() };
    let offset = buffer.position_to_offset_utf16(convert_position(position)) as u32;

    let context = detect_context(&buffer, offset, params.context.as_ref());

    match context {
        Context::Member { receiver_offset } => member_completion(db, file, receiver_offset),
        Context::Type => type_completion(db, file, offset),
        Context::Expr => expr_completion(db, file, offset),
        Context::Import => import_completion(db),
        Context::AfterIf => vec![make_keyword_item("else")],
    }
}

enum Context {
    Expr,
    Member { receiver_offset: u32 },
    Type,
    Import,
    AfterIf,
}

fn detect_context(buf: &TextBuffer, offset: u32, ctx: Option<&LspContext>) -> Context {
    if let Some(c) = ctx {
        if c.trigger_character.as_deref() == Some(".") {
            return Context::Member { receiver_offset: offset.saturating_sub(1) };
        }
    }

    let line_text = buf.line_text_at(offset);
    let before_cursor = line_prefix_at(&buf, offset);

    if before_cursor.trim_end().ends_with('.') {
        let recv = offset.saturating_sub(1);
        return Context::Member { receiver_offset: recv };
    }
    if before_cursor.trim_start().starts_with("import") {
        return Context::Import;
    }
    if before_cursor.trim_end().ends_with(':') {
        return Context::Type;
    }
    Context::Expr
}
```

### 21.3. Completion expression

```rust
fn expr_completion(db: &AxleDb, file: FileId, offset: u32) -> Vec<CompletionItem> {
    let hir = db.hir(file);
    let span_index = db.span_index(file);
    let local_syms = axle_sema::indexes::local_scope::scope_at(&hir, &span_index, SourceId(file.0), offset);
    let global = db.symbol_index(file);
    let globals: Vec<_> = global.iter_all().collect();

    let mut items = Vec::new();
    for sym in local_syms.iter().chain(globals.into_iter()) {
        items.push(symbol_to_completion(sym));
    }
    // Keywords
    for kw in &["let", "fn", "class", "struct", "if", "else", "while", "for", "return", "new", "match"] {
        items.push(CompletionItem {
            label: kw.to_string(),
            kind: Some(CompletionItemKind::KEYWORD),
            ..Default::default()
        });
    }
    items
}

fn symbol_to_completion(sym: &Symbol) -> CompletionItem {
    let kind = match sym.kind {
        SymbolKind::Function => CompletionItemKind::FUNCTION,
        SymbolKind::Parameter => CompletionItemKind::VARIABLE,
        SymbolKind::Local => CompletionItemKind::VARIABLE,
        SymbolKind::Type => CompletionItemKind::STRUCT,
        SymbolKind::Field => CompletionItemKind::FIELD,
        SymbolKind::Method => CompletionItemKind::METHOD,
        SymbolKind::Constructor => CompletionItemKind::CONSTRUCTOR,
        SymbolKind::Destructor => CompletionItemKind::METHOD,
        SymbolKind::EnumVariant => CompletionItemKind::ENUM_MEMBER,
        SymbolKind::Builtin => CompletionItemKind::FUNCTION,
    };
    CompletionItem {
        label: sym.name.clone(),
        kind: Some(kind),
        detail: sym.signature.clone(),
        documentation: sym.doc.as_ref().map(|d| lsp_types::Documentation::MarkupContent(MarkupContent {
            kind: MarkupKind::Markdown,
            value: d.clone(),
        })),
        ..Default::default()
    }
}
```

### 21.4. Completion members

```rust
fn member_completion(db: &AxleDb, file: FileId, receiver_offset: u32) -> Vec<CompletionItem> {
    let hir = db.hir(file);
    let span_index = db.span_index(file);
    let Some(recv_ref) = span_index.node_at(SourceId(file.0), receiver_offset) else { return Vec::new(); };
    let Some(HirNode::Expr(recv)) = hir.resolve_node(recv_ref) else { return Vec::new(); };

    let members = axle_sema::indexes::type_members::members_of_type(&hir, &recv.ty);
    members.iter().map(symbol_to_completion).collect()
}
```

### 21.5. Completion types

```rust
fn type_completion(db: &AxleDb, file: FileId, _offset: u32) -> Vec<CompletionItem> {
    let mut items = Vec::new();
    for prim in &["i8", "i16", "i32", "i64", "f32", "f64", "bool", "char", "string", "void"] {
        items.push(CompletionItem {
            label: prim.to_string(),
            kind: Some(CompletionItemKind::TYPE_PARAMETER),
            ..Default::default()
        });
    }
    let global = db.symbol_index(file);
    for sym in global.iter_all().filter(|s| matches!(s.kind, SymbolKind::Type)) {
        items.push(symbol_to_completion(sym));
    }
    items
}
```

### 21.6. Completion imports

```rust
fn import_completion(db: &AxleDb) -> Vec<CompletionItem> {
    let meta = db.stdlib_metadata();
    meta.modules.iter().map(|m| CompletionItem {
        label: m.path.clone(),
        kind: Some(CompletionItemKind::MODULE),
        ..Default::default()
    }).collect()
}
```

### 21.7. Filtering

VSCode filtre côté client. On retourne tout, VSCode trie par pertinence selon le préfixe tapé. À terme, on peut envoyer des scores de pertinence via `sortText`.

### 21.8. Tests

```rust
#[test]
fn completion_on_dot_shows_fields() {
    let src = "class User { name : string } fn f() : void { let u = new User(); u. }";
    let items = completion_at(src, Position { line: 0, character: 64 }, Some("."));
    let labels: Vec<_> = items.iter().map(|i| i.label.as_str()).collect();
    assert!(labels.contains(&"name"));
}

#[test]
fn completion_expr_includes_locals() {
    let src = "fn f() : void { let abc = 1; a }";
    let items = completion_at(src, Position { line: 0, character: 30 }, None);
    let labels: Vec<_> = items.iter().map(|i| i.label.as_str()).collect();
    assert!(labels.contains(&"abc"));
}
```

---

<a id="22-document-symbols"></a>

## 22. Document symbols (outline)

### 22.1. Implémentation

```rust
// crates/axle_lsp/src/handlers/document_symbols.rs
use lsp_types::{DocumentSymbol, DocumentSymbolResponse, SymbolKind as LspSymbolKind};

pub fn compute(db: &AxleDb, file_tracker: &FileTracker, file: FileId) -> Option<DocumentSymbolResponse> {
    let hir = db.hir(file);
    let buffer = file_tracker.buffer(file)?;
    let mut symbols = Vec::new();

    for f in &hir.functions {
        if f.span.source != SourceId(file.0) { continue; }
        symbols.push(function_to_symbol(f, &buffer, &hir));
    }
    for (id, def) in hir.types_iter() {
        if def.span().source != SourceId(file.0) { continue; }
        symbols.push(type_def_to_symbol(id, def, &buffer, &hir));
    }

    Some(DocumentSymbolResponse::Nested(symbols))
}

fn function_to_symbol(f: &HirFunction, buffer: &TextBuffer, _hir: &HirProgram) -> DocumentSymbol {
    DocumentSymbol {
        name: f.name.clone(),
        detail: None,
        kind: LspSymbolKind::FUNCTION,
        tags: None,
        range: span_to_range(buffer, f.span),
        selection_range: span_to_range(buffer, f.span),
        children: Some(vec![]),
        deprecated: None,
    }
}

fn type_def_to_symbol(_id: TypeId, def: &HirTypeDef, buffer: &TextBuffer, hir: &HirProgram) -> DocumentSymbol {
    let (name, kind, children) = match def {
        HirTypeDef::Class { name, fields, methods, .. } => {
            let mut children = Vec::new();
            for f in fields {
                children.push(field_to_symbol(f, buffer));
            }
            for &mid in methods {
                children.push(function_to_symbol(hir.function(mid), buffer, hir));
            }
            (name.clone(), LspSymbolKind::CLASS, children)
        }
        HirTypeDef::Struct { name, fields, .. } => {
            let children: Vec<_> = fields.iter().map(|f| field_to_symbol(f, buffer)).collect();
            (name.clone(), LspSymbolKind::STRUCT, children)
        }
        HirTypeDef::Enum { name, variants } => {
            let children: Vec<_> = variants.iter().map(|v| DocumentSymbol {
                name: v.name.clone(),
                kind: LspSymbolKind::ENUM_MEMBER,
                range: span_to_range(buffer, v.span),
                selection_range: span_to_range(buffer, v.span),
                children: Some(vec![]),
                detail: None, tags: None, deprecated: None,
            }).collect();
            (name.clone(), LspSymbolKind::ENUM, children)
        }
        HirTypeDef::Interface { name, .. } => (name.clone(), LspSymbolKind::INTERFACE, vec![]),
        HirTypeDef::Alias { name, .. } => (name.clone(), LspSymbolKind::TYPE_PARAMETER, vec![]),
    };

    DocumentSymbol {
        name, detail: None, kind,
        range: span_to_range(buffer, def.span()),
        selection_range: span_to_range(buffer, def.span()),
        children: Some(children),
        tags: None, deprecated: None,
    }
}

fn field_to_symbol(f: &HirField, buffer: &TextBuffer) -> DocumentSymbol {
    DocumentSymbol {
        name: f.name.clone(),
        kind: LspSymbolKind::FIELD,
        range: span_to_range(buffer, f.span),
        selection_range: span_to_range(buffer, f.span),
        children: Some(vec![]),
        detail: None, tags: None, deprecated: None,
    }
}
```

### 22.2. Tests

```rust
#[test]
fn doc_symbols_lists_functions_and_classes() {
    let src = "fn foo() : void {}\nclass Bar { x : i32 }";
    let response = doc_symbols(src);
    let nested = match response.unwrap() {
        DocumentSymbolResponse::Nested(v) => v,
        _ => panic!(),
    };
    assert_eq!(nested.len(), 2);
    assert_eq!(nested[0].name, "foo");
    assert_eq!(nested[1].name, "Bar");
}
```

---

<a id="23-workspace-symbols"></a>

## 23. Workspace symbols

Ctrl+T dans VSCode — recherche fuzzy sur tout le workspace.

```rust
// crates/axle_lsp/src/handlers/workspace_symbols.rs
pub fn compute(db: &AxleDb, file_tracker: &FileTracker, query: &str) -> Vec<WorkspaceSymbol> {
    let all_symbols = db.workspace_symbols();
    let mut results = Vec::new();
    for sym in all_symbols.iter() {
        if fuzzy_match(&sym.name, query) {
            let Some(span) = sym.definition_span else { continue; };
            let fid = FileId(span.source.0);
            let Some(uri) = file_tracker.url_for(fid) else { continue; };
            let Some(buffer) = file_tracker.buffer(fid) else { continue; };
            results.push(WorkspaceSymbol {
                name: sym.name.clone(),
                kind: symbol_kind_to_lsp(sym.kind),
                tags: None,
                container_name: None,
                location: OneOf::Left(Location {
                    uri,
                    range: span_to_range(&buffer, span),
                }),
                data: None,
            });
        }
    }
    results.truncate(200);
    results
}

fn fuzzy_match(name: &str, query: &str) -> bool {
    if query.is_empty() { return true; }
    let name_lower = name.to_lowercase();
    let query_lower = query.to_lowercase();
    let mut qit = query_lower.chars();
    let mut qch = qit.next();
    for nch in name_lower.chars() {
        if let Some(c) = qch {
            if c == nch { qch = qit.next(); }
        }
    }
    qch.is_none()
}
```

---

<a id="24-signature-help"></a>

## 24. Signature help

Quand l'utilisateur tape `foo(`, afficher la signature dans une infobox.

```rust
// crates/axle_lsp/src/handlers/signature_help.rs
use lsp_types::{SignatureHelp, SignatureInformation};

pub fn compute(
    db: &AxleDb,
    file_tracker: &FileTracker,
    file: FileId,
    position: Position,
) -> Option<SignatureHelp> {
    let buffer = file_tracker.buffer(file)?;
    let offset = buffer.position_to_offset_utf16(convert_position(position)) as u32;
    let text = buffer.to_string();
    let (call_start, arg_index) = find_enclosing_call(&text, offset as usize)?;

    let span_index = db.span_index(file);
    let callee_ref = span_index.node_at(SourceId(file.0), (call_start as u32).saturating_sub(1))?;
    let hir = db.hir(file);

    // Extraire la fonction appelée
    let f = match hir.resolve_node(callee_ref)? {
        HirNode::Expr(e) => {
            match &e.kind {
                HirExprKind::Call { target: HirCallTarget::Function(id), .. } => hir.function(*id),
                _ => return None,
            }
        }
        HirNode::Function(f) => f,
        _ => return None,
    };

    Some(SignatureHelp {
        signatures: vec![SignatureInformation {
            label: render_function_signature(f, &hir),
            documentation: None,
            parameters: Some(f.params.iter().map(|p| lsp_types::ParameterInformation {
                label: lsp_types::ParameterLabel::Simple(p.name.clone()),
                documentation: None,
            }).collect()),
            active_parameter: Some(arg_index as u32),
        }],
        active_signature: Some(0),
        active_parameter: Some(arg_index as u32),
    })
}

fn find_enclosing_call(text: &str, offset: usize) -> Option<(usize, usize)> {
    let mut paren_depth = 0i32;
    let mut arg_index = 0;
    let bytes = text.as_bytes();
    for i in (0..offset).rev() {
        match bytes[i] {
            b')' => paren_depth += 1,
            b'(' => {
                if paren_depth == 0 { return Some((i, arg_index)); }
                paren_depth -= 1;
            }
            b',' if paren_depth == 0 => arg_index += 1,
            _ => {}
        }
    }
    None
}
```

---

<a id="25-formatting"></a>

## 25. Formatting

**Déféré à Phase 4+.** Pas de formatter Axle aujourd'hui. Squelette :

```rust
pub fn compute(db: &AxleDb, _file_tracker: &FileTracker, file: FileId) -> Vec<TextEdit> {
    let parse_result = db.parse(file);
    if !parse_result.errors.is_empty() { return Vec::new(); }
    // TODO: axle_fmt::format(&parse_result.program)
    Vec::new()
}
```

---

<a id="26-rename"></a>

## 26. Rename

### 26.1. Implémentation

```rust
// crates/axle_lsp/src/handlers/rename.rs
use lsp_types::{WorkspaceEdit, TextEdit, DocumentChanges, TextDocumentEdit, OptionalVersionedTextDocumentIdentifier};
use std::collections::HashMap;

pub fn compute(
    db: &AxleDb,
    file_tracker: &FileTracker,
    file: FileId,
    position: Position,
    new_name: &str,
) -> Option<WorkspaceEdit> {
    if !is_valid_identifier(new_name) { return None; }

    let buffer = file_tracker.buffer(file)?;
    let offset = buffer.position_to_offset_utf16(convert_position(position)) as u32;
    let span_index = db.span_index(file);
    let node_ref = span_index.node_at(SourceId(file.0), offset)?;
    let hir = db.hir(file);
    let def_ref = resolve_to_definition(&hir, node_ref)?;

    let mut edits_by_uri: HashMap<Url, Vec<TextEdit>> = HashMap::new();

    for &fid in db.all_source_files().iter() {
        let Some(fbuf) = file_tracker.buffer(fid) else { continue; };
        let Some(furi) = file_tracker.url_for(fid) else { continue; };
        let ref_index = db.reference_index(fid);
        for usage in ref_index.references_to(def_ref) {
            edits_by_uri.entry(furi.clone()).or_default().push(TextEdit {
                range: span_to_range(&fbuf, usage.span),
                new_text: new_name.into(),
            });
        }
    }

    // Déclaration
    if let Some(def_span) = definition_span(&hir, def_ref) {
        let fid = FileId(def_span.source.0);
        if let (Some(fbuf), Some(furi)) = (file_tracker.buffer(fid), file_tracker.url_for(fid)) {
            edits_by_uri.entry(furi).or_default().push(TextEdit {
                range: span_to_range(&fbuf, def_span),
                new_text: new_name.into(),
            });
        }
    }

    if edits_by_uri.is_empty() { return None; }

    let document_changes: Vec<_> = edits_by_uri.into_iter().map(|(uri, edits)| {
        TextDocumentEdit {
            text_document: OptionalVersionedTextDocumentIdentifier { uri, version: None },
            edits: edits.into_iter().map(OneOf::Left).collect(),
        }
    }).collect();

    Some(WorkspaceEdit {
        document_changes: Some(DocumentChanges::Edits(document_changes)),
        ..Default::default()
    })
}

fn is_valid_identifier(s: &str) -> bool {
    if s.is_empty() { return false; }
    let mut chars = s.chars();
    let first = chars.next().unwrap();
    if !first.is_ascii_alphabetic() && first != '_' { return false; }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}
```

### 26.2. Prepare rename

```rust
pub fn prepare(
    db: &AxleDb,
    file_tracker: &FileTracker,
    file: FileId,
    position: Position,
) -> Option<PrepareRenameResponse> {
    let buffer = file_tracker.buffer(file)?;
    let offset = buffer.position_to_offset_utf16(convert_position(position)) as u32;
    let span_index = db.span_index(file);
    let node_ref = span_index.node_at(SourceId(file.0), offset)?;
    let hir = db.hir(file);

    // Refuser de rename les prelude symbols
    if let HirNode::Function(f) = hir.resolve_node(node_ref)? {
        if is_stdlib_prelude(&f.name) { return None; }
    }

    let def_ref = resolve_to_definition(&hir, node_ref)?;
    let span = definition_span(&hir, def_ref)?;
    Some(PrepareRenameResponse::Range(span_to_range(&buffer, span)))
}
```

### 26.3. Tests

```rust
#[test]
fn rename_produces_edits_for_all_usages() {
    let src = "fn foo() : void {}\nfn main() : void { foo(); foo(); }";
    let edits = rename_at(src, Position { line: 0, character: 3 }, "bar").unwrap();
    let total: usize = match edits.document_changes.unwrap() {
        DocumentChanges::Edits(v) => v.iter().map(|e| e.edits.len()).sum(),
        _ => 0,
    };
    assert_eq!(total, 3);   // 1 décl + 2 usages
}
```

---

<a id="27-code-actions"></a>

## 27. Code actions (quick fixes)

### 27.1. Implémentation

```rust
// crates/axle_lsp/src/handlers/code_action.rs
use lsp_types::{CodeAction, CodeActionKind, CodeActionContext, CodeActionResponse, NumberOrString, TextEdit, WorkspaceEdit};

pub fn compute(
    db: &AxleDb,
    file_tracker: &FileTracker,
    file: FileId,
    range: Range,
    context: CodeActionContext,
) -> Vec<CodeActionResponse> {
    let mut actions = Vec::new();
    for diag in &context.diagnostics {
        let code = match &diag.code {
            Some(NumberOrString::String(s)) => s.as_str(),
            _ => continue,
        };
        match code {
            "E0009" => {
                if let Some(fix) = suggest_similar_variable(db, file, file_tracker, diag) {
                    actions.push(CodeActionResponse::CodeAction(fix));
                }
            }
            "E0022" => {
                if let Some(fix) = suggest_similar_field(db, file, file_tracker, diag) {
                    actions.push(CodeActionResponse::CodeAction(fix));
                }
            }
            _ => {}
        }
    }
    actions
}

fn suggest_similar_variable(
    db: &AxleDb,
    file: FileId,
    file_tracker: &FileTracker,
    diag: &Diagnostic,
) -> Option<CodeAction> {
    let buffer = file_tracker.buffer(file)?;
    let offset = buffer.position_to_offset_utf16(convert_position(diag.range.start)) as u32;
    let span_index = db.span_index(file);
    let hir = db.hir(file);
    let all_symbols = axle_sema::indexes::local_scope::scope_at(&hir, &span_index, SourceId(file.0), offset);

    let bad_name = extract_bad_name(&diag.message)?;
    let closest = all_symbols.iter().min_by_key(|s| levenshtein(&s.name, &bad_name))?;
    if levenshtein(&closest.name, &bad_name) > 3 { return None; }

    let uri = file_tracker.url_for(file)?;
    let edit = TextEdit { range: diag.range, new_text: closest.name.clone() };
    let mut changes = HashMap::new();
    changes.insert(uri, vec![edit]);

    Some(CodeAction {
        title: format!("Change to `{}`", closest.name),
        kind: Some(CodeActionKind::QUICKFIX),
        edit: Some(WorkspaceEdit { changes: Some(changes), ..Default::default() }),
        diagnostics: Some(vec![diag.clone()]),
        is_preferred: Some(true),
        ..Default::default()
    })
}

fn levenshtein(a: &str, b: &str) -> usize {
    let (alen, blen) = (a.chars().count(), b.chars().count());
    let a: Vec<_> = a.chars().collect();
    let b: Vec<_> = b.chars().collect();
    let mut dp = vec![vec![0usize; blen + 1]; alen + 1];
    for i in 0..=alen { dp[i][0] = i; }
    for j in 0..=blen { dp[0][j] = j; }
    for i in 1..=alen {
        for j in 1..=blen {
            let cost = if a[i-1] == b[j-1] { 0 } else { 1 };
            dp[i][j] = (dp[i-1][j] + 1)
                .min(dp[i][j-1] + 1)
                .min(dp[i-1][j-1] + cost);
        }
    }
    dp[alen][blen]
}

fn extract_bad_name(message: &str) -> Option<String> {
    // Message format : "undefined variable 'foo'"
    let start = message.find('\'')?;
    let rest = &message[start + 1..];
    let end = rest.find('\'')?;
    Some(rest[..end].into())
}
```

### 27.2. Autres code actions potentielles

- `E0008` undefined type → suggest similar type
- `E0024` type mismatch → suggest cast
- Missing `return` → auto-insert
- Unused variable → rename with `_` prefix

---

<a id="28-inlay-hints"></a>

## 28. Inlay hints

Annotations inline dans l'éditeur pour les types inférés, noms des paramètres, etc.

### 28.1. Implémentation

```rust
// crates/axle_lsp/src/handlers/inlay_hints.rs
use lsp_types::{InlayHint, InlayHintKind, InlayHintLabel};

pub fn compute(
    db: &AxleDb,
    file_tracker: &FileTracker,
    file: FileId,
    range: Range,
) -> Vec<InlayHint> {
    let hir = db.hir(file);
    let Some(buffer) = file_tracker.buffer(file) else { return Vec::new() };
    let mut hints = Vec::new();

    // Type hints on `let` without explicit annotation
    for f in &hir.functions {
        if f.span.source != SourceId(file.0) { continue; }
        for local in &f.locals {
            if local.type_explicit { continue; }
            let pos = buffer.offset_to_position(local.name_span.end.0 as usize);
            hints.push(InlayHint {
                position: lsp_types::Position { line: pos.line, character: pos.character },
                label: InlayHintLabel::String(format!(": {}", render_hir_type(&local.ty, &hir))),
                kind: Some(InlayHintKind::TYPE),
                text_edits: None,
                tooltip: None,
                padding_left: None,
                padding_right: None,
                data: None,
            });
        }
    }

    // Parameter name hints at call sites
    // TODO: walk call expressions, add name hints before each argument

    hints.retain(|h| hint_in_range(h, range));
    hints
}
```

**Note** : `HirLocal` doit avoir un flag `type_explicit: bool` et `name_span: Span`. À ajouter dans V3.1 (extension de §L-02 et L-03 dans V3.1 pour que ces spans soient préservés).

---

<a id="29-semantic-tokens"></a>

## 29. Semantic tokens (coloration sémantique)

Coloration basée sur l'analyse sémantique, plus précise que TextMate.

### 29.1. Legend

```rust
// crates/axle_lsp/src/server.rs
use lsp_types::{SemanticTokenType, SemanticTokenModifier, SemanticTokensLegend};

impl AxleLanguageServer {
    pub fn semantic_tokens_legend(&self) -> SemanticTokensLegend {
        SemanticTokensLegend {
            token_types: vec![
                SemanticTokenType::KEYWORD,
                SemanticTokenType::CLASS,
                SemanticTokenType::STRUCT,
                SemanticTokenType::FUNCTION,
                SemanticTokenType::METHOD,
                SemanticTokenType::VARIABLE,
                SemanticTokenType::PARAMETER,
                SemanticTokenType::PROPERTY,   // fields
                SemanticTokenType::TYPE,
                SemanticTokenType::ENUM,
                SemanticTokenType::ENUM_MEMBER,
                SemanticTokenType::INTERFACE,
                SemanticTokenType::NUMBER,
                SemanticTokenType::STRING,
                SemanticTokenType::COMMENT,
                SemanticTokenType::OPERATOR,
            ],
            token_modifiers: vec![
                SemanticTokenModifier::DECLARATION,
                SemanticTokenModifier::DEFINITION,
                SemanticTokenModifier::READONLY,
                SemanticTokenModifier::STATIC,
                SemanticTokenModifier::DEPRECATED,
                SemanticTokenModifier::MODIFICATION,
            ],
        }
    }
}
```

### 29.2. Implémentation

```rust
// crates/axle_lsp/src/handlers/semantic_tokens.rs
use lsp_types::{SemanticToken, SemanticTokens, SemanticTokensResult};

pub fn compute(
    db: &AxleDb,
    file_tracker: &FileTracker,
    file: FileId,
) -> Option<SemanticTokensResult> {
    let hir = db.hir(file);
    let buffer = file_tracker.buffer(file)?;

    // Collect all spans + token types via HirVisitor
    let mut collector = SemanticTokenCollector {
        tokens: Vec::new(),
        current_owner: None,
        hir: &hir,
        file_source: SourceId(file.0),
    };
    for f in &hir.functions {
        if f.span.source != SourceId(file.0) { continue; }
        collector.current_owner = Some(HirOwner::Function(f.id));
        collector.tokens.push((f.span, 3 /* FUNCTION */, 1 << 0 /* DECLARATION */));
        collector.visit_block(&f.body);
    }
    for (_id, def) in hir.types_iter() {
        if def.span().source != SourceId(file.0) { continue; }
        let idx = match def {
            HirTypeDef::Class { .. } => 1, HirTypeDef::Struct { .. } => 2,
            HirTypeDef::Enum { .. } => 9, HirTypeDef::Interface { .. } => 11,
            _ => 8,
        };
        collector.tokens.push((def.span(), idx, 1 << 0));
    }

    // Sort by start offset
    collector.tokens.sort_by_key(|(s, _, _)| (s.source.0, s.start.0));

    // Encode as delta pairs (protocol LSP)
    let encoded = encode_as_delta(&collector.tokens, &buffer);
    Some(SemanticTokensResult::Tokens(SemanticTokens { result_id: None, data: encoded }))
}

fn encode_as_delta(tokens: &[(Span, u32, u32)], buffer: &TextBuffer) -> Vec<SemanticToken> {
    let mut result = Vec::with_capacity(tokens.len());
    let mut prev_line = 0u32;
    let mut prev_col = 0u32;
    for (span, ty, mods) in tokens {
        let start_pos = buffer.offset_to_position(span.start.0 as usize);
        let end_pos = buffer.offset_to_position(span.end.0 as usize);
        if start_pos.line != end_pos.line { continue; }   // multi-line tokens non supportés

        let line = start_pos.line;
        let col = start_pos.character;
        let len = end_pos.character.saturating_sub(col);

        let delta_line = line - prev_line;
        let delta_start = if delta_line == 0 { col - prev_col } else { col };

        result.push(SemanticToken {
            delta_line,
            delta_start,
            length: len,
            token_type: *ty,
            token_modifiers_bitset: *mods,
        });

        prev_line = line;
        prev_col = col;
    }
    result
}
```

---

# Partie V — Extension VSCode

<a id="30-vscode-struct"></a>

## 30. Structure de l'extension

### 30.1. Arborescence

```
vscode-axle/
├── package.json
├── tsconfig.json
├── LICENSE
├── README.md
├── CHANGELOG.md
├── .vscodeignore
├── icons/
│   └── axle.png
├── syntaxes/
│   └── axle.tmLanguage.json
├── language-configuration.json
├── snippets/
│   └── axle.json
├── src/
│   ├── extension.ts
│   └── config.ts
└── out/                        # compilé
```

### 30.2. `package.json`

```json
{
  "name": "axle",
  "displayName": "Axle Language",
  "description": "Language support for Axle",
  "version": "0.1.0",
  "publisher": "axle-lang",
  "icon": "icons/axle.png",
  "engines": { "vscode": "^1.80.0" },
  "categories": ["Programming Languages", "Linters", "Snippets"],
  "keywords": ["axle", "language", "compiler"],
  "repository": {
    "type": "git",
    "url": "https://github.com/axle-lang/vscode-axle"
  },
  "activationEvents": [
    "onLanguage:axle"
  ],
  "main": "./out/extension.js",
  "contributes": {
    "languages": [{
      "id": "axle",
      "aliases": ["Axle", "axle"],
      "extensions": [".axle"],
      "configuration": "./language-configuration.json"
    }],
    "grammars": [{
      "language": "axle",
      "scopeName": "source.axle",
      "path": "./syntaxes/axle.tmLanguage.json"
    }],
    "snippets": [{
      "language": "axle",
      "path": "./snippets/axle.json"
    }],
    "configuration": {
      "title": "Axle",
      "properties": {
        "axle.server.path": {
          "type": "string",
          "default": "",
          "description": "Path to axle-lsp binary. If empty, looks up in PATH."
        },
        "axle.trace.server": {
          "type": "string",
          "enum": ["off", "messages", "verbose"],
          "default": "off",
          "description": "Trace LSP communication."
        },
        "axle.inlayHints.enable": {
          "type": "boolean",
          "default": true,
          "description": "Enable inlay hints for inferred types."
        }
      }
    }
  },
  "scripts": {
    "vscode:prepublish": "tsc -p ./",
    "compile": "tsc -p ./",
    "watch": "tsc -w -p ./",
    "package": "vsce package"
  },
  "devDependencies": {
    "@types/node": "^20.0.0",
    "@types/vscode": "^1.80.0",
    "@vscode/vsce": "^2.22.0",
    "typescript": "^5.3.0"
  },
  "dependencies": {
    "vscode-languageclient": "^9.0.1"
  }
}
```

### 30.3. `extension.ts`

```typescript
import * as vscode from 'vscode';
import * as path from 'path';
import { LanguageClient, LanguageClientOptions, ServerOptions, TransportKind } from 'vscode-languageclient/node';

let client: LanguageClient | undefined;

export async function activate(context: vscode.ExtensionContext) {
    const config = vscode.workspace.getConfiguration('axle');
    let serverPath = config.get<string>('server.path') || 'axle-lsp';

    // Resolve absolute if relative
    if (!path.isAbsolute(serverPath) && serverPath.includes(path.sep)) {
        serverPath = path.join(context.extensionPath, serverPath);
    }

    const serverOptions: ServerOptions = {
        run: { command: serverPath, transport: TransportKind.stdio },
        debug: {
            command: serverPath,
            transport: TransportKind.stdio,
            options: { env: { ...process.env, RUST_LOG: 'axle_lsp=debug' } },
        },
    };

    const clientOptions: LanguageClientOptions = {
        documentSelector: [{ scheme: 'file', language: 'axle' }],
        synchronize: {
            fileEvents: vscode.workspace.createFileSystemWatcher('**/*.axle'),
        },
        initializationOptions: {
            inlayHints: { enable: config.get('inlayHints.enable', true) },
        },
        traceOutputChannel: vscode.window.createOutputChannel('Axle LSP Trace'),
    };

    client = new LanguageClient('axle-lsp', 'Axle Language Server', serverOptions, clientOptions);

    context.subscriptions.push({
        dispose: () => client?.stop(),
    });

    try {
        await client.start();
        vscode.window.setStatusBarMessage('Axle LSP started', 3000);
    } catch (err) {
        vscode.window.showErrorMessage(`Failed to start axle-lsp: ${err}`);
    }

    // Restart command
    context.subscriptions.push(
        vscode.commands.registerCommand('axle.restart', async () => {
            await client?.restart();
            vscode.window.showInformationMessage('Axle LSP restarted');
        })
    );
}

export function deactivate(): Thenable<void> | undefined {
    return client?.stop();
}
```

### 30.4. `language-configuration.json`

```json
{
  "comments": {
    "lineComment": "//",
    "blockComment": ["/*", "*/"]
  },
  "brackets": [
    ["{", "}"],
    ["[", "]"],
    ["(", ")"]
  ],
  "autoClosingPairs": [
    { "open": "{", "close": "}" },
    { "open": "[", "close": "]" },
    { "open": "(", "close": ")" },
    { "open": "\"", "close": "\"", "notIn": ["string"] },
    { "open": "'", "close": "'", "notIn": ["string", "comment"] }
  ],
  "surroundingPairs": [
    ["{", "}"], ["[", "]"], ["(", ")"], ["\"", "\""], ["'", "'"]
  ],
  "indentationRules": {
    "increaseIndentPattern": "^.*\\{[^}\"']*$",
    "decreaseIndentPattern": "^\\s*\\}"
  }
}
```

---

<a id="31-textmate"></a>

## 31. Grammaire TextMate pour la coloration

### 31.1. `syntaxes/axle.tmLanguage.json`

```json
{
  "$schema": "https://raw.githubusercontent.com/martinring/tmlanguage/master/tmlanguage.json",
  "name": "Axle",
  "scopeName": "source.axle",
  "patterns": [
    { "include": "#comments" },
    { "include": "#keywords" },
    { "include": "#strings" },
    { "include": "#numbers" },
    { "include": "#types" },
    { "include": "#functions" }
  ],
  "repository": {
    "comments": {
      "patterns": [
        { "name": "comment.line.double-slash.axle", "match": "//.*$" },
        {
          "name": "comment.block.axle",
          "begin": "/\\*",
          "end": "\\*/"
        }
      ]
    },
    "keywords": {
      "patterns": [
        {
          "name": "keyword.control.axle",
          "match": "\\b(if|else|while|for|do|return|break|continue|throw|try|catch|match|when|defer|spawn|await|async|in|synchronized)\\b"
        },
        {
          "name": "keyword.declaration.axle",
          "match": "\\b(fn|class|struct|interface|enum|type|impl|import|export|let|const|static|extends|implements|native|mut|own|shared|new|free)\\b"
        },
        {
          "name": "constant.language.axle",
          "match": "\\b(true|false|null|this|self|super)\\b"
        },
        {
          "name": "keyword.operator.axle",
          "match": "(\\+|\\-|\\*|/|%|==|!=|<=|>=|<|>|&&|\\|\\||!|=|\\+=|\\-=|\\*=|/=|&|\\||\\^|~|<<|>>|\\?:)"
        }
      ]
    },
    "strings": {
      "name": "string.quoted.double.axle",
      "begin": "\"",
      "end": "\"",
      "patterns": [
        { "name": "constant.character.escape.axle", "match": "\\\\(n|t|r|\\\\|\"|0|x[0-9a-fA-F]{2}|u\\{[0-9a-fA-F]+\\})" }
      ]
    },
    "numbers": {
      "patterns": [
        { "name": "constant.numeric.hex.axle", "match": "\\b0x[0-9a-fA-F_]+\\b" },
        { "name": "constant.numeric.binary.axle", "match": "\\b0b[01_]+\\b" },
        { "name": "constant.numeric.float.axle", "match": "\\b\\d[\\d_]*\\.\\d[\\d_]*([eE][+-]?\\d+)?\\b" },
        { "name": "constant.numeric.integer.axle", "match": "\\b\\d[\\d_]*\\b" }
      ]
    },
    "types": {
      "patterns": [
        { "name": "entity.name.type.primitive.axle", "match": "\\b(i8|i16|i32|i64|u8|u16|u32|u64|f32|f64|bool|char|string|void)\\b" },
        { "name": "entity.name.type.class.axle", "match": "\\b[A-Z][a-zA-Z0-9_]*\\b" }
      ]
    },
    "functions": {
      "patterns": [
        {
          "name": "entity.name.function.axle",
          "match": "\\b(fn)\\s+([a-zA-Z_][a-zA-Z0-9_]*)",
          "captures": {
            "1": { "name": "keyword.declaration.axle" },
            "2": { "name": "entity.name.function.axle" }
          }
        },
        {
          "name": "meta.function-call.axle",
          "match": "\\b([a-z_][a-zA-Z0-9_]*)\\s*\\(",
          "captures": {
            "1": { "name": "entity.name.function.axle" }
          }
        }
      ]
    }
  }
}
```

### 31.2. Superposition avec semantic tokens

Le LSP envoie en plus des semantic tokens qui affinent/remplacent la coloration TextMate. L'utilisateur final voit :
- Coloration TextMate (rapide, même quand LSP pas démarré)
- Puis coloration sémantique (précise, montre la vraie nature des identifiers) dès que LSP répond

---

<a id="32-snippets"></a>

## 32. Snippets et completions statiques

### 32.1. `snippets/axle.json`

```json
{
  "Function": {
    "prefix": "fn",
    "body": [
      "fn ${1:name}(${2:params}) : ${3:void} {",
      "    $0",
      "}"
    ],
    "description": "Function declaration"
  },
  "Class": {
    "prefix": "class",
    "body": [
      "class ${1:Name} {",
      "    ${2:field} : ${3:type},",
      "    $0",
      "}"
    ],
    "description": "Class declaration"
  },
  "If": {
    "prefix": "if",
    "body": [
      "if (${1:cond}) {",
      "    $0",
      "}"
    ]
  },
  "If-else": {
    "prefix": "ife",
    "body": [
      "if (${1:cond}) {",
      "    ${2}",
      "} else {",
      "    $0",
      "}"
    ]
  },
  "For loop": {
    "prefix": "for",
    "body": [
      "for (let ${1:i} = 0; ${1:i} < ${2:n}; ${1:i}++) {",
      "    $0",
      "}"
    ]
  },
  "For-of": {
    "prefix": "forof",
    "body": [
      "for (${1:x} of ${2:iter}) {",
      "    $0",
      "}"
    ]
  },
  "Main": {
    "prefix": "main",
    "body": [
      "fn main() : void {",
      "    $0",
      "}"
    ]
  },
  "Print": {
    "prefix": "print",
    "body": "println(\"$0\");"
  }
}
```

---

<a id="33-publication"></a>

## 33. Publication sur le marketplace

### 33.1. Préparation

```bash
# Installer vsce
npm install -g @vscode/vsce

# Tester localement
cd vscode-axle
npm install
npm run compile
vsce package  # crée vscode-axle-0.1.0.vsix

# Installer manuellement dans VSCode pour tester
code --install-extension vscode-axle-0.1.0.vsix
```

### 33.2. Publisher account

1. Créer un compte Azure DevOps
2. Créer un Personal Access Token avec scope "Marketplace (Publish)"
3. `vsce create-publisher axle-lang`
4. `vsce login axle-lang`

### 33.3. Publication

```bash
vsce publish
```

### 33.4. Configuration du binaire

Le binaire `axle-lsp` doit être accessible. Options :
- **Bundle dans l'extension** (si on veut zéro config)
- **Requérir une install séparée** via `cargo install axle-lsp` (simple, standard Rust)
- **Détection automatique** : chercher dans PATH, sinon demander à l'utilisateur

Recommandation v0.1 : install séparée, documentation claire. v1.0+ : bundle par plateforme (Linux x64, macOS ARM64, Windows x64).

---

# Partie VI — Tests et qualité

<a id="34-tests-unit"></a>

## 34. Tests unitaires des queries

### 34.1. Harness de base

```rust
// crates/axle_lsp/tests/common/mod.rs
use axle_lsp::db::{AxleDb, FileId};
use std::sync::Arc;

pub fn fresh_db() -> AxleDb { AxleDb::new() }

pub fn setup_with_file(src: &str) -> (AxleDb, FileId) {
    let mut db = fresh_db();
    let file = FileId(0);
    db.update_file(file, Arc::new(src.into()), Arc::new("/test.axle".into()));
    (db, file)
}
```

### 34.2. Tests de queries

```rust
// crates/axle_lsp/tests/queries.rs
use axle_lsp::db::*;
mod common;
use common::*;

#[test]
fn parse_caches_when_text_unchanged() {
    let (mut db, file) = setup_with_file("fn f() {}");
    let p1 = db.parse(file);
    let p2 = db.parse(file);
    assert!(Arc::ptr_eq(&p1, &p2));   // salsa a caché
}

#[test]
fn parse_invalidated_by_text_change() {
    let (mut db, file) = setup_with_file("fn f() {}");
    let _p1 = db.parse(file);
    db.set_source_text(file, Arc::new("fn g() {}".into()));
    let _p2 = db.parse(file);
    // Pas d'assertion ptr_eq — on s'attend à ce que ce soit différent
}

#[test]
fn hir_shortcircuits_on_comment_change() {
    let (mut db, file) = setup_with_file("fn f() { let x = 1; }");
    let h1 = db.hir(file);
    db.set_source_text(file, Arc::new("fn f() { /* comment */ let x = 1; }".into()));
    let h2 = db.hir(file);
    // Si commentaires ignorés par le parser, salsa short-circuit
    assert!(Arc::ptr_eq(&h1, &h2));
}

#[test]
fn diagnostics_include_parser_and_sema_errors() {
    let (db, file) = setup_with_file("fn f() { let x = ; let y = nope; }");
    let diags = db.diagnostics(file);
    assert!(diags.len() >= 2);
}
```

### 34.3. Tests de handlers

```rust
// crates/axle_lsp/tests/hover.rs
use axle_lsp::handlers::hover;
use axle_lsp::file_tracker::FileTracker;
use lsp_types::Position;

#[test]
fn hover_on_int_literal_shows_i32() {
    let src = "fn f() : void { let x = 42; }";
    let (db, file) = common::setup_with_file(src);
    let ft = FileTracker::default();
    ft.on_open("file:///test.axle".parse().unwrap(), 1, src.into());

    let hover = hover::compute(&db, &ft, file, Position { line: 0, character: 24 });
    assert!(hover.is_some());
    let contents = match hover.unwrap().contents {
        HoverContents::Markup(m) => m.value,
        _ => panic!(),
    };
    assert!(contents.contains("i32"));
}
```

### 34.4. Tests de performance (benchmarks)

```rust
// crates/axle_lsp/benches/bench_queries.rs
use criterion::{black_box, criterion_group, criterion_main, Criterion};
use axle_lsp::db::*;
use std::sync::Arc;

fn bench_parse_1000_lines(c: &mut Criterion) {
    let src = generate_axle_1000_lines();
    c.bench_function("parse_1000_lines_cold", |b| {
        b.iter(|| {
            let mut db = AxleDb::new();
            db.update_file(FileId(0), Arc::new(src.clone()), Arc::new("/t.axle".into()));
            black_box(db.parse(FileId(0)));
        })
    });
    c.bench_function("parse_1000_lines_cached", |b| {
        let mut db = AxleDb::new();
        db.update_file(FileId(0), Arc::new(src.clone()), Arc::new("/t.axle".into()));
        let _ = db.parse(FileId(0));
        b.iter(|| { black_box(db.parse(FileId(0))); })
    });
}

fn bench_hover_response_time(c: &mut Criterion) {
    // Idem
}

criterion_group!(benches, bench_parse_1000_lines, bench_hover_response_time);
criterion_main!(benches);
```

**Objectifs de perf** :
- `parse` cold : < 50 ms sur 1 kloc
- `parse` cached : < 1 μs (just a lookup)
- `hir` cold : < 200 ms sur 1 kloc
- `hover` full path : < 30 ms

---

<a id="35-tests-integration"></a>

## 35. Tests d'intégration LSP

### 35.1. Mock client

```rust
// crates/axle_lsp/tests/common/mock_client.rs
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader, BufWriter};
use tokio::process::{Child, Command};
use serde_json::{json, Value};

pub struct MockClient {
    stdin: BufWriter<tokio::process::ChildStdin>,
    stdout: BufReader<tokio::process::ChildStdout>,
    process: Child,
    next_id: i32,
}

impl MockClient {
    pub async fn spawn() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_axle-lsp"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn().expect("spawn axle-lsp");
        let stdin = BufWriter::new(child.stdin.take().unwrap());
        let stdout = BufReader::new(child.stdout.take().unwrap());
        MockClient { stdin, stdout, process: child, next_id: 0 }
    }

    pub async fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let msg = json!({
            "jsonrpc": "2.0", "id": self.next_id,
            "method": method, "params": params,
        });
        self.send(&msg).await;
        self.read_response().await
    }

    pub async fn notify(&mut self, method: &str, params: Value) {
        let msg = json!({
            "jsonrpc": "2.0",
            "method": method, "params": params,
        });
        self.send(&msg).await;
    }

    async fn send(&mut self, msg: &Value) {
        let body = serde_json::to_string(msg).unwrap();
        let header = format!("Content-Length: {}\r\n\r\n", body.len());
        self.stdin.write_all(header.as_bytes()).await.unwrap();
        self.stdin.write_all(body.as_bytes()).await.unwrap();
        self.stdin.flush().await.unwrap();
    }

    async fn read_response(&mut self) -> Value {
        // Read Content-Length header
        let mut header = String::new();
        loop {
            let mut byte = [0u8; 1];
            self.stdout.read_exact(&mut byte).await.unwrap();
            header.push(byte[0] as char);
            if header.ends_with("\r\n\r\n") { break; }
        }
        let len: usize = header.lines().next().unwrap()
            .strip_prefix("Content-Length: ").unwrap().parse().unwrap();
        let mut buf = vec![0u8; len];
        self.stdout.read_exact(&mut buf).await.unwrap();
        serde_json::from_slice(&buf).unwrap()
    }
}

impl Drop for MockClient {
    fn drop(&mut self) {
        let _ = self.process.start_kill();
    }
}
```

### 35.2. Test initialize → hover

```rust
// crates/axle_lsp/tests/integration_hover.rs
use serde_json::json;
mod common;
use common::mock_client::MockClient;

#[tokio::test]
async fn lsp_hover_end_to_end() {
    let mut client = MockClient::spawn().await;

    // initialize
    let init_response = client.request("initialize", json!({
        "processId": null,
        "rootUri": "file:///tmp",
        "capabilities": {}
    })).await;
    assert!(init_response["result"].is_object());

    // initialized
    client.notify("initialized", json!({})).await;

    // didOpen
    client.notify("textDocument/didOpen", json!({
        "textDocument": {
            "uri": "file:///tmp/test.axle",
            "languageId": "axle",
            "version": 1,
            "text": "fn main() : void { let x = 42; }"
        }
    })).await;

    // hover
    let hover = client.request("textDocument/hover", json!({
        "textDocument": { "uri": "file:///tmp/test.axle" },
        "position": { "line": 0, "character": 24 }
    })).await;
    let contents = &hover["result"]["contents"]["value"];
    assert!(contents.as_str().unwrap().contains("i32"));

    // shutdown
    client.request("shutdown", json!({})).await;
    client.notify("exit", json!({})).await;
}
```

### 35.3. Test diagnostics publishing

```rust
#[tokio::test]
async fn lsp_publishes_diagnostics_on_open() {
    let mut client = MockClient::spawn().await;
    client.request("initialize", json!({"processId": null, "rootUri": "file:///tmp", "capabilities": {}})).await;
    client.notify("initialized", json!({})).await;

    client.notify("textDocument/didOpen", json!({
        "textDocument": {
            "uri": "file:///tmp/err.axle",
            "languageId": "axle", "version": 1,
            "text": "fn f() : void { let x = unknown; }"
        }
    })).await;

    // Attendre la notification publishDiagnostics
    let notif = client.wait_for_notification("textDocument/publishDiagnostics", std::time::Duration::from_secs(2)).await;
    let diags = notif["params"]["diagnostics"].as_array().unwrap();
    assert!(!diags.is_empty());
    assert_eq!(diags[0]["severity"], 1);   // Error
}
```

### 35.4. Test rename cross-file

```rust
#[tokio::test]
async fn lsp_rename_works_across_files() {
    // Setup 2 fichiers dont 1 utilise une fonction de l'autre
    // Envoyer rename, vérifier que les deux fichiers sont dans les edits
}
```

---

<a id="36-benchmarks"></a>

## 36. Benchmarks et budgets de latence

### 36.1. Les budgets

| Request | Budget p50 | Budget p95 | Timeout |
|---------|------------|------------|---------|
| `initialize` | 200 ms | 500 ms | 3 s |
| `hover` | 30 ms | 100 ms | 1 s |
| `completion` | 50 ms | 200 ms | 1 s |
| `goto-definition` | 50 ms | 150 ms | 1 s |
| `find-references` | 100 ms | 500 ms | 3 s |
| `rename` | 200 ms | 800 ms | 3 s |
| `document-symbols` | 30 ms | 100 ms | 1 s |
| `publish-diagnostics` | 300 ms | 1000 ms | 5 s |
| `semantic-tokens/full` | 100 ms | 300 ms | 2 s |

### 36.2. Instrumentation

Chaque handler doit émettre un trace :

```rust
use tracing::instrument;

#[instrument(skip(db, file_tracker), fields(file = file.0))]
pub fn compute(db: &AxleDb, file_tracker: &FileTracker, file: FileId, position: Position) -> Option<Hover> {
    let start = std::time::Instant::now();
    let result = compute_inner(db, file_tracker, file, position);
    let elapsed = start.elapsed();
    tracing::info!(elapsed_ms = elapsed.as_millis() as u64, "hover done");
    result
}
```

### 36.3. Histogrammes

En prod, on peut exposer les métriques via un channel `axle/metrics` que VSCode peut logger. Pour l'instant, uniquement tracing.

### 36.4. Test de charge

```rust
// Simuler 20 édits rapides, vérifier que la file ne déborde pas
#[tokio::test]
async fn handles_20_rapid_edits() {
    let mut client = MockClient::spawn().await;
    // ... init ...
    for i in 0..20 {
        client.notify("textDocument/didChange", json!({
            "textDocument": { "uri": "file:///t.axle", "version": i+1 },
            "contentChanges": [{ "text": format!("fn f() {{ let x{} = 1; }}", i) }]
        })).await;
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
    // Attendre que les diagnostics finales soient publiés
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    // Pas d'assertion structure — juste vérifier que le serveur n'a pas crashé
}
```

---

<a id="37-robustness"></a>

## 37. Robustesse : crash recovery, memory leaks

### 37.1. Panic safety

Un panic dans un handler **doit** :
1. Être catch par tower-lsp
2. Ne pas faire crasher le serveur entier
3. Logguer la panic avec un tracing::error!

```rust
// crates/axle_lsp/src/server.rs
async fn hover(&self, params: HoverParams) -> jsonrpc::Result<Option<Hover>> {
    let uri = params.text_document_position_params.text_document.uri.clone();
    let result = std::panic::AssertUnwindSafe(self.hover_inner(params)).catch_unwind().await;
    match result {
        Ok(r) => r,
        Err(panic) => {
            tracing::error!(?uri, ?panic, "hover panicked");
            Ok(None)
        }
    }
}
```

### 37.2. Memory profiling

Salsa garde tout en cache. Un LSP qui tourne 8 heures peut bouffer 1-2 Go. Stratégies :

1. **LRU sur les queries les plus coûteuses** (rule of thumb : max 50 fichiers cachés)
2. **Purge à `didClose`** : quand un fichier est fermé, libérer les caches le concernant
3. **Monitor resident memory** : en debug, afficher la RAM utilisée toutes les 60 s

### 37.3. Restart automatique côté client

VSCode peut relancer le LSP en cas de crash. Via `package.json` :
```json
"contributes": {
  "debuggers": [...],
  "languages": [...]
},
"extensionDependencies": [],
"capabilities": {
  "untrustedWorkspaces": { "supported": false, "description": "Axle LSP runs arbitrary code" }
}
```

Dans `extension.ts`, configurer le `LanguageClient` avec une politique de restart :
```typescript
const clientOptions: LanguageClientOptions = {
  // ...
  errorHandler: {
    error: (err, msg, count) => ({ action: ErrorAction.Continue }),
    closed: () => ({ action: CloseAction.DoNotRestart }),  // ou Restart après N crashs
  },
};
```

### 37.4. Tests crash recovery

Difficiles à faire en unit test. Plutôt des tests manuels / QA :
- Démarrer VSCode, ouvrir un gros projet
- Tuer `axle-lsp` manuellement
- Vérifier que VSCode affiche un message et propose de relancer
- Relancer via commande `axle.restart`

---

# Partie VII — Déploiement et maintenance

<a id="38-installation"></a>

## 38. Installation utilisateur

### 38.1. Scenarios

**Scenario 1 — utilisateur Rust** :
```bash
cargo install axle-lsp
# puis dans VSCode : install "Axle Language Support"
```

**Scenario 2 — utilisateur qui ne veut pas Cargo** :
Binaries pré-compilés distribués via GitHub Releases :
```
axle-lsp-v0.1.0-x86_64-linux-gnu.tar.gz
axle-lsp-v0.1.0-x86_64-linux-musl.tar.gz
axle-lsp-v0.1.0-x86_64-apple-darwin.tar.gz
axle-lsp-v0.1.0-aarch64-apple-darwin.tar.gz
axle-lsp-v0.1.0-x86_64-pc-windows-msvc.zip
```

Script d'install :
```bash
#!/usr/bin/env bash
curl -L https://github.com/axle-lang/axle-lsp/releases/latest/download/axle-lsp-$(uname -m)-$(uname -s).tar.gz | tar xz
mv axle-lsp /usr/local/bin/
```

**Scenario 3 — bundled dans l'extension VSCode** (v1.0+) :
L'extension contient le binaire pour chaque OS, detect l'arch à l'activation, lance le bon.

### 38.2. Détection / diagnostic

```typescript
// extension.ts
async function ensureLspAvailable(context: vscode.ExtensionContext): Promise<string | undefined> {
    const configured = vscode.workspace.getConfiguration('axle').get<string>('server.path');
    if (configured) return configured;

    // Chercher dans PATH
    try {
        const which = require('child_process').execSync('which axle-lsp', { encoding: 'utf-8' }).trim();
        if (which) return which;
    } catch {}

    // Proposer l'installation
    const choice = await vscode.window.showInformationMessage(
        'axle-lsp not found. Install it?',
        'Install via cargo', 'Download binary', 'Cancel'
    );
    if (choice === 'Install via cargo') {
        // Lance `cargo install axle-lsp` dans un terminal
        const term = vscode.window.createTerminal('Install axle-lsp');
        term.sendText('cargo install axle-lsp');
        term.show();
    }
    return undefined;
}
```

---

<a id="39-logging"></a>

## 39. Logging, telemetry, error reporting

### 39.1. Logging côté server

Utiliser `tracing` (déjà en dépendance) avec un layer vers stderr :

```rust
// crates/axle_lsp/src/logging.rs
use tracing_subscriber::{fmt, prelude::*, EnvFilter};

pub fn init() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("axle_lsp=info,axle_sema=warn,axle_parser=warn"));
    tracing_subscriber::registry()
        .with(filter)
        .with(fmt::layer()
            .with_writer(std::io::stderr)
            .with_target(false)
            .without_time())
        .init();
}
```

### 39.2. Log forwarding vers VSCode

VSCode peut afficher les logs dans le canal "Output". tower-lsp expose ça via `window/logMessage` qu'on peut utiliser depuis le code :

```rust
impl AxleLanguageServer {
    async fn log_to_client(&self, typ: MessageType, msg: impl Into<String>) {
        self.client.log_message(typ, msg.into()).await;
    }
}
```

Utile pour les messages critiques (erreurs, warnings de config).

### 39.3. Telemetry

**Non implémenté dans v1.0.** Trop sensible (données privées user code), aucun besoin métier à ce stade. Quand le projet sera mature, possible d'opt-in.

### 39.4. Error reporting

Fournir une commande `axle.reportIssue` qui ouvre un browser vers GitHub avec les infos pré-remplies :
- Version de axle-lsp
- Version de l'extension
- OS
- Snippet du fichier (si l'utilisateur consent)

```typescript
// extension.ts
vscode.commands.registerCommand('axle.reportIssue', () => {
    const version = client?.initializeResult?.serverInfo?.version || 'unknown';
    const body = `
**axle-lsp version**: ${version}
**OS**: ${process.platform} ${process.arch}
**VSCode**: ${vscode.version}

**Description**:
<!-- Describe your issue here -->
`;
    vscode.env.openExternal(vscode.Uri.parse(
        `https://github.com/axle-lang/vscode-axle/issues/new?body=${encodeURIComponent(body)}`
    ));
});
```

---

<a id="40-versioning"></a>

## 40. Mise à jour et versioning

### 40.1. SemVer

- `axle-lsp` suit SemVer : `0.x` jusqu'à stabilité, `1.0` quand ready for prod
- Extension `vscode-axle` suit indépendamment
- **Compatibilité** : l'extension v0.N doit supporter axle-lsp v0.N et v0.(N-1)

### 40.2. Version check au démarrage

```typescript
// extension.ts
client.onReady().then(() => {
    const serverVersion = client.initializeResult?.serverInfo?.version;
    const extVersion = context.extension.packageJSON.version;
    if (!isCompatible(extVersion, serverVersion)) {
        vscode.window.showWarningMessage(
            `Axle LSP version (${serverVersion}) may not be compatible with extension (${extVersion}). Consider upgrading.`
        );
    }
});
```

### 40.3. Breaking changes protocol

Tout changement dans `initializationOptions` ou capabilities = version bump majeur. Document les changements dans `CHANGELOG.md`.

---

# Partie VIII — Planning

<a id="41-phases"></a>

## 41. Les 5 phases d'implémentation

### Phase 1 — Fondations salsa + diagnostics (2 semaines)

**Pré-requis** : audit V3.1 complètement appliqué.

**Objectif** : diagnostics en temps réel fonctionnent dans VSCode.

- Sem 1 :
  - Créer crate `axle_lsp` avec dépendances tower-lsp + salsa
  - `AxleDb` avec inputs et queries basiques (`parse`, `analysis`, `diagnostics`)
  - `FileTracker` avec DashMap
  - `TextBuffer` avec Rope, `apply_edits`
  - Handlers `initialize`, `initialized`, `shutdown`, `did_open`, `did_change`, `did_close`, `did_save`
- Sem 2 :
  - Handler `publish_diagnostics` fonctionnel
  - Tests unitaires des queries (caching, short-circuit, invalidation)
  - Tests intégration avec mock client (initialize → didOpen → diagnostics reçus)
  - Extension VSCode squelette qui lance axle-lsp

**Livrable** : `F5` dans VSCode sur un sample Axle, voir les erreurs apparaître en rouge.

### Phase 2 — Hover + goto-def + document-symbols (2 semaines)

**Objectif** : navigation basique dans le code.

- Sem 3 :
  - Handler `hover` avec types rendus en markdown
  - Handler `goto_definition` local (même fichier)
  - Handler `document_symbols` (outline panel)
- Sem 4 :
  - Extension `goto_definition` cross-file (via tous les fichiers ouverts dans db)
  - Refactor : conversions `SourceId ↔ FileId ↔ Url` centralisées
  - Tests intégration end-to-end pour chacun des 3 handlers

**Livrable** : Ctrl+clic qui marche, hover qui affiche des types, panel outline qui liste fonctions/classes.

### Phase 3 — Completion + references + signature help (3 semaines)

**Objectif** : la feature-star de tout LSP sérieux.

- Sem 5 :
  - Handler `completion` : expr context + members context
  - Détection de contexte robuste (parsing partial du buffer avant cursor)
- Sem 6 :
  - Handler `completion` : types context + imports context
  - Handler `signature_help`
  - Handler `find_references`
- Sem 7 :
  - Handler `rename` (prepare + compute)
  - Tests performance : hover/completion < budgets
  - Tuning : trigger characters, filtres

**Livrable** : typing avec auto-complete qui marche, F2 pour rename.

### Phase 4 — Code actions + inlay hints + semantic tokens (2 semaines)

**Objectif** : les features qui différencient un bon LSP d'un LSP moyen.

- Sem 8 :
  - Handler `code_action` : quick fixes pour E0009, E0022
  - Levenshtein pour suggestions
- Sem 9 :
  - Handler `inlay_hints` : types inférés sur `let`
  - Handler `semantic_tokens` : coloration améliorée
  - Workspace symbols (Ctrl+T)

**Livrable** : IDE experience complète de qualité "rust-analyzer light".

### Phase 5 — Robustesse + publication (1 semaine)

- Panic handlers partout
- Tests de stress (20 edits rapides, gros fichier)
- Documentation utilisateur (README, CHANGELOG)
- Publication marketplace
- Distribution binaires

**Livrable** : `v0.1.0` publié.

**Total : 10 semaines** full-time pour le scope complet. MVP (Phase 1+2) : 4 semaines.

---

<a id="42-checklist"></a>

## 42. Checklist finale

### 42.1. Phase 1 — Fondations

- [ ] Crate `axle_lsp` créé avec toutes les dépendances
- [ ] `AxleDb` implémente `salsa::Database`
- [ ] Queries : `source_text`, `parse`, `analysis`, `hir`, `span_index`, `symbol_index`, `reference_index`, `diagnostics`
- [ ] Short-circuit testé (commentaire changé → HIR reste le même)
- [ ] `FileTracker` avec URL↔FileId bidirectionnel
- [ ] `TextBuffer` via ropey, `apply_edits` testé avec line endings Unix/CRLF
- [ ] UTF-16 offsets corrects (test avec emojis)
- [ ] `initialize` retourne des capabilities valides
- [ ] `shutdown` + `exit` proprement nettoyage
- [ ] `did_open` / `did_change` / `did_close` wire la db
- [ ] `publish_diagnostics` émis après chaque changement
- [ ] Logs vont sur stderr, jamais stdout
- [ ] Panic handlers en place sur chaque async fn handler
- [ ] Mock client fonctionnel pour tests intégration
- [ ] `cargo test -p axle_lsp` passe

### 42.2. Phase 2 — Navigation

- [ ] `hover` affiche type + span range correct
- [ ] `hover` sur un nom inconnu → None (pas d'erreur)
- [ ] `hover` sur keyword → None
- [ ] `goto_definition` résout local → param → function → type
- [ ] `goto_definition` cross-file fonctionne (stdlib + user files)
- [ ] `document_symbols` nested liste classes avec leurs méthodes/fields
- [ ] `document_symbols` ignore les symboles importés
- [ ] Tests intégration : 3 scénarios par handler

### 42.3. Phase 3 — Code intelligence

- [ ] Détection contexte completion : 5 contextes distincts testés
- [ ] Completion expr : propose locals, params, fonctions, types, keywords
- [ ] Completion members : propose fields + méthodes du type receiver
- [ ] Completion types : prims + types user
- [ ] Completion imports : modules stdlib
- [ ] `signature_help` : affiche la signature + active parameter
- [ ] `signature_help` : gère les calls imbriqués (arg_index correct)
- [ ] `find_references` : locals + fonctions + méthodes + fields
- [ ] `find_references` : tous les fichiers ouverts scannés
- [ ] `rename` : prepare_rename refuse les prelude symbols
- [ ] `rename` : workspace edit inclut décl + usages de tous fichiers
- [ ] `rename` : valide le nouveau nom (identifier rules)
- [ ] Budget perf : hover p95 < 100 ms testé avec criterion

### 42.4. Phase 4 — Features avancées

- [ ] `code_action` : au moins 2 quick fixes (undefined variable, undefined field)
- [ ] `code_action` : Levenshtein filtre les suggestions (distance ≤ 3)
- [ ] `inlay_hints` : type hints sur `let` sans annotation explicite
- [ ] `inlay_hints` : retournés seulement dans le range visible
- [ ] `semantic_tokens` : legend exposée dans capabilities
- [ ] `semantic_tokens/full` : encode tous les identifiers avec le bon type
- [ ] `workspace_symbols` : fuzzy match fonctionne, résultats limités à 200

### 42.5. Extension VSCode

- [ ] `package.json` bien configuré (publisher, keywords, icon)
- [ ] `extension.ts` lance axle-lsp + gère les erreurs de spawn
- [ ] Commande `axle.restart` présente
- [ ] Grammar TextMate : comments, keywords, strings, numbers, types, functions colorés
- [ ] `language-configuration.json` : brackets, auto-closing, indentation
- [ ] `snippets/axle.json` : au moins 7 snippets standard
- [ ] Settings : `axle.server.path`, `axle.trace.server`, `axle.inlayHints.enable`
- [ ] Testé localement via `vsce package` + install manuel
- [ ] Documentation `README.md` avec captures d'écran

### 42.6. Qualité

- [ ] Aucun `println!` dans le codebase `axle_lsp`
- [ ] Tous les handlers wrappés dans `catch_unwind`
- [ ] Tous les appels `db.*` dans `spawn_blocking`
- [ ] Cancellation propage du LSP vers salsa
- [ ] 30+ tests unitaires + 15+ tests intégration
- [ ] Budgets de latence respectés : mesurés via criterion
- [ ] Memory usage stable après 100 edits (pas de leak évident)

### 42.7. Déploiement

- [ ] Release binaries pour Linux x64, macOS ARM64, macOS x64, Windows x64
- [ ] Publication sur crates.io via `cargo publish`
- [ ] Publication sur vscode marketplace via `vsce publish`
- [ ] GitHub Releases avec notes + archives
- [ ] Documentation : section dans le README Axle principal pointant vers l'extension

### 42.8. Documentation

- [ ] `README-LSP.md` à la racine du projet Axle
- [ ] `crates/axle_lsp/README.md` avec architecture
- [ ] Commentaires de niveau module sur `db/`, `handlers/`, `file_tracker.rs`
- [ ] `CONTRIBUTING.md` pour les devs externes voulant contribuer
- [ ] `CHANGELOG.md` maintenu à chaque release

---

## ANNEXES

### A. Références externes

- LSP Specification : https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/
- tower-lsp : https://github.com/ebkalderon/tower-lsp
- salsa : https://github.com/salsa-rs/salsa
- rust-analyzer architecture : https://github.com/rust-analyzer/rust-analyzer/blob/master/docs/dev/architecture.md
- ropey : https://github.com/cessen/ropey

### B. LSP methods implémentées par version

| Method | Phase |
|--------|-------|
| `initialize` | 1 |
| `initialized` | 1 |
| `shutdown` | 1 |
| `textDocument/didOpen` | 1 |
| `textDocument/didChange` | 1 |
| `textDocument/didSave` | 1 |
| `textDocument/didClose` | 1 |
| `textDocument/publishDiagnostics` | 1 |
| `textDocument/hover` | 2 |
| `textDocument/definition` | 2 |
| `textDocument/documentSymbol` | 2 |
| `textDocument/completion` | 3 |
| `textDocument/signatureHelp` | 3 |
| `textDocument/references` | 3 |
| `textDocument/rename` | 3 |
| `textDocument/prepareRename` | 3 |
| `textDocument/codeAction` | 4 |
| `textDocument/inlayHint` | 4 |
| `textDocument/semanticTokens/full` | 4 |
| `workspace/symbol` | 4 |
| `textDocument/formatting` | 5+ |

### C. Glossaire

- **LSP** : Language Server Protocol, spec pour l'interaction IDE ↔ language server
- **DAP** : Debug Adapter Protocol, cousin LSP pour le debugging (cf. AXLE_DEBUGGER_SPEC.md)
- **Query** : dans salsa, une fonction pure avec résultat caché
- **Revision** : compteur salsa, incrémenté à chaque `set_input`
- **Snapshot** : lecture point-in-time de la database salsa, thread-safe
- **Short-circuit** : optimisation salsa quand une query retourne un résultat égal à l'ancien
- **TextMate grammar** : format de grammaire JSON/plist pour coloration syntaxique
- **Inlay hint** : texte affiché inline dans l'éditeur (ex: types inférés)
- **Semantic token** : token colorisé basé sur l'analyse sémantique, plus précis que TextMate
- **Code action** : suggestion ou fix proposé par le LSP (quick fixes, refactors)

### D. FAQ

**Q : Pourquoi salsa et pas un cache maison ?**
R : salsa gère automatiquement les dépendances entre queries, l'invalidation récursive, la cancellation. Écrire ça à la main = 1000+ lignes de code subtile.

**Q : Pourquoi tower-lsp et pas lsp-server ?**
R : tower-lsp donne des types LSP strongly-typed + intégration tokio native. lsp-server est plus bas niveau (JSON raw), plus de boilerplate.

**Q : L'extension VSCode et axle-lsp doivent-ils être versionnés ensemble ?**
R : Non — indépendamment. Mais l'extension doit tester la compat au démarrage (§40.2).

**Q : Comment gérer les gros projets (10k+ fichiers) ?**
R : Pas supporté dans v1.0. La query `workspace_symbols` scale en O(N). Phase 6+ : lazy loading des fichiers, compression des indexes.

**Q : Et les binaires stripped ?**
R : Hors scope — c'est pour le debugger, pas le LSP.

**Q : Comment déboguer axle-lsp lui-même ?**
R : Lancer VSCode avec `RUST_LOG=axle_lsp=debug`, regarder l'output channel "Axle LSP Trace". Pour du debug Rust : `lldb` sur le process `axle-lsp` une fois qu'il tourne, ou lancer l'extension en "Extension Development Host".

---

*Document produit le 20 avril 2026 — version 1.0. À réviser quand les features avancées (closures, async, génériques) seront implémentées dans Axle, car elles nécessiteront des adaptations du LSP (completion dans les closures, hover sur futures, etc.).*
