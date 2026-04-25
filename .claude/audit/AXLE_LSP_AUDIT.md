# AUDIT `axle_lsp` — DIAGNOSTIC, BUGS, PLAN DE POLISSAGE

> **STATUS — 2026-04-25** : the three critical bugs are all closed.
> `prepareRename` does real work (`rename::prepare` walks the span
> index, classifies the cursor, and returns a `RangeWithPlaceholder`),
> LSP positions convert through `column_bytes_to_utf16` in
> `axle_common::source`, and `signatureHelp` on method calls now
> resolves the actual `MethodId` instead of picking `methods.first()`.
> Priority 5 (salsa incremental) is tracked under
> `.claude/roadmap/remaining.md#priority-2--lsp-phase-5-salsa-incremental-layer`.
> Remaining items from §4 (BUG-LSP-04 active_param, BUG-LSP-05
> debounce, BUG-LSP-06 `=>` match, BUG-LSP-07 message coupling,
> BUG-LSP-08 MAX_RESULTS per document, BUG-LSP-09 substring vs fuzzy)
> and the seven §5 minor bugs are all still open — no production
> blocker; scheduled as the crate grows usage.

> **Destinataire** : Claude Code (implémentation)
> **Périmètre** : `crates/axle_lsp/` (1 crate, ~18 fichiers source, ~23 tests)
> **Objet** : auditer le Language Server Axle implémenté récemment,
> classer ses bugs par sévérité, et fournir un plan de correctifs
> actionnable.
>
> **Complémentaire à** :
> - `.claude/docs/specs/12-TOOLING-LSP.md` (spec fonctionnel)
>
> **Thèse en trois phrases** :
> 1. `axle_lsp` est **le crate le plus soigné** du projet Axle. Architecture
>    propre (1 module par capability LSP), panic safety universelle via
>    `catch_unwind`, commentaires honnêtes sur les limitations, tests
>    thématiques bien structurés. Il n'y a **pas** de refonte à faire.
> 2. ~~Trois bugs bloquants~~ Les trois bugs bloquants sont fixés :
>    `prepareRename` fait le vrai travail, `signatureHelp` résout la
>    bonne méthode, les positions LSP sont en UTF-16 code units
>    conformément au spec.
> 3. Les autres limitations (~13 bugs mineurs à majeurs) sont documentées
>    dans le code comme « MVP assumé » et sont sans gravité. Le travail
>    restant est de l'ordre de **1 à 2 jours de polish**, pas d'une refonte.

---

## TABLE DES MATIÈRES

1. [État général du crate](#1-état-général-du-crate)
2. [Architecture](#2-architecture)
3. [Bugs critiques (3)](#3-bugs-critiques)
4. [Bugs majeurs (6)](#4-bugs-majeurs)
5. [Bugs mineurs (7)](#5-bugs-mineurs)
6. [Couverture des tests](#6-couverture-des-tests)
7. [Points forts à préserver](#7-points-forts-à-préserver)
8. [Plan de correction — 1 à 2 jours](#8-plan-de-correction--1-à-2-jours)
9. [Extensions futures (hors scope MVP)](#9-extensions-futures-hors-scope-mvp)
10. [Résumé exécutif](#10-résumé-exécutif)

---

## 1. État général du crate

### 1.1. Inventaire des fichiers

| Fichier | LoC | Responsabilité |
|---|---|---|
| `lib.rs` | 59 | Point d'entrée module + docstring inventaire |
| `analysis.rs` | 96 | Pipeline complète lex+parse+sema → `AnalysisReport` |
| `document.rs` | 60 | Rope + cache d'analyse par document |
| `server.rs` | 337 | Dispatcher `tower-lsp`, capabilities, handlers |
| `diagnostics.rs` | 109 | Mapping des erreurs vers `lsp_types::Diagnostic` |
| `conversions.rs` | 40 | LSP `Position` ↔ byte offset dans la rope |
| `hover.rs` | 191 | Hover : type + kind au curseur |
| `goto.rs` | 150 | `goto_definition` : locals, params, fns, fields, types |
| `document_symbols.rs` | 227 | Outline nested (classes contiennent leurs méthodes) |
| `completion.rs` | 159 | Keywords + stdlib + user symbols (no context) |
| `signature_help.rs` | 154 | Signature du Call englobant + active_parameter |
| `references.rs` | 195 | Walks HIR pour collecter usages d'un `RefTarget` |
| `rename.rs` | 156 | `prepareRename` + `rename` avec validation d'identifier |
| `inlay_hints.rs` | 129 | `: T` sur les `let` dans la range visible |
| `semantic_tokens.rs` | 165 | Coloration par classification d'expression HIR |
| `code_actions.rs` | 176 | Quick-fixes E0002 via Levenshtein |
| `workspace_symbols.rs` | 131 | Recherche par substring sur docs ouverts |
| `stdlib.rs` | 24 | Désérialisation cache `StdlibMetadata` |
| `logging.rs` | 24 | Tracing subscriber → stderr |
| `bin/axle-lsp.rs` | 21 | Entrée stdio tokio |
| **Total code** | **~2600** | — |

### 1.2. Inventaire des tests

| Fichier | Tests | Thème |
|---|---|---|
| `tests/smoke.rs` | 4 | Pipeline `analyze_once`, cache stdlib, round-trip parse |
| `tests/handlers.rs` | 7 | hover, goto, docSymbols, completion, diagnostics |
| `tests/p1.rs` | 6 | signature_help, references, rename |
| `tests/p2.rs` | 4 | inlay_hints, semantic_tokens |
| `tests/p2_extras.rs` | 4 | code_actions, workspace_symbols |
| **Total** | **25** | — |

### 1.3. Dépendances

```toml
axle_ast axle_common axle_hir axle_parser axle_sema axle_stdlib
bincode dashmap ropey serde_json tokio tower-lsp tracing tracing-subscriber
```

Tout est standard pour un serveur LSP en Rust. Aucune dette hors des
dépendances compiler internes (qui elles ont leurs propres problèmes
documentés dans `AXLE_SEMA_CODEGEN_REARCHITECTURE.md`).

### 1.4. Classification qualitative

Pour chaque aspect du crate, je donne une note sur 5 et une justification.

| Aspect | Note | Justification |
|---|---|---|
| **Séparation des préoccupations** | 5/5 | 1 module = 1 capability LSP. `server.rs` est un pur dispatcher. |
| **Résistance aux pannes** | 5/5 | `catch_unwind` sur chaque handler, un bug ne tue pas le serveur. |
| **Documentation du code** | 5/5 | Chaque fichier ouvre sur une docstring expliquant *quoi*, *pourquoi*, *limites connues*. Annonces spec-§ précises. |
| **Honnêteté des limitations** | 5/5 | Chaque « TODO » est un commentaire qui cite le spec et dit quand il sera levé. Pas de bug silencieux non documenté. |
| **Couverture capabilities** | 5/5 | P0+P1+P2 du spec §12 livrés : hover, def, docSymbol, completion, sigHelp, refs, rename, codeAction, wsSymbol, inlayHint, semanticTokens. |
| **Correction des handlers** | 3/5 | 3 bugs critiques visibles à la première utilisation (voir §3). Dispatch exhaustif mais quelques cas limites faux. |
| **UTF-16 LSP compliance** | 1/5 | Byte offset traité comme UTF-16 code unit. Documenté mais pas implémenté. Casse tout code non-ASCII. |
| **Performance** | 2/5 | Pas de debounce sur `reanalyze`. Full pipeline à chaque keystroke. OK pour <1 kLOC, pas au-delà. |
| **Couverture de tests** | 3/5 | 25 tests, thématiques, mais **aucun test ne couvre les 3 bugs critiques** — c'est pourquoi ils sont passés inaperçus. |
| **Salsa / incrementalité** | 0/5 | Absent, et c'est assumé dans le spec (Phase 5). |

**Note globale pondérée** : 3.8/5. Excellent squelette, quelques bugs de polissage à fixer pour passer à 4.5/5.

### 1.5. Comparaison avec sema/codegen

| Critère | axle_sema | axle_codegen | axle_lsp |
|---|---|---|---|
| Bugs documentés dans le code | Nombreux | Nombreux | Rares, explicites |
| Sentinelles non spec | 7 (u32::MAX, id(0)...) | 4+ | 0 |
| Violations de spec documenté | 6+ | 5+ | 0 |
| Duplication massive | 7 helpers d'assignability | 45 labels inline | Minime |
| Tests nombreux mais ratent les bugs | Oui (164 tests core) | Oui (~90) | Oui (25) |
| Architecture cohérente | Moyenne (dualité Unit, sentinelles) | Moyenne (AST leaks) | **Excellente** |

Le LSP est **clairement au-dessus** des deux autres en termes de maturité
d'architecture. Les bugs qu'il contient sont **ponctuels et isolés**, pas
structurels.

---

## 2. Architecture

### 2.1. Flux de données

```
  ┌──────────────┐     JSON-RPC sur stdio     ┌──────────────┐
  │   Editor     │ ◄─────────────────────────► │   server.rs  │
  │  (VSCode,    │                             │  (dispatcher)│
  │   neovim)    │                             └──────┬───────┘
  └──────────────┘                                    │
                                                       │ route par
                                                       │ handler
                                                       ▼
  ┌────────────────────────────────────────────────────────────┐
  │                       AxleLanguageServer                     │
  │                                                              │
  │  documents: DashMap<Url, Document>                           │
  │                                                              │
  │  didOpen / didChange ──► reanalyze(uri)                      │
  │                              │                                │
  │                              ▼                                │
  │                         analyze_once(source, path)            │
  │                              │                                │
  │              ┌───────────────┼───────────────┐                │
  │              ▼               ▼               ▼                │
  │         tokenize         parse           sema (analyze_       │
  │                                           with_stdlib)        │
  │              │               │               │                │
  │              └───────────────┴───────────────┘                │
  │                              │                                │
  │                              ▼                                │
  │                    AnalysisReport {                           │
  │                      source_map, source_id,                   │
  │                      lex_errors, parse_errors,                │
  │                      semantic_errors,                         │
  │                      analysis: Option<{hir, span_index}>      │
  │                    }                                          │
  │                              │                                │
  │                              ▼                                │
  │                  Document { rope, version,                    │
  │                             report, last_good_analysis }      │
  │                                                                │
  │  Request handlers (hover, goto, ...)                          │
  │  ─────────────────────────────────────                        │
  │  catch_unwind(AssertUnwindSafe(|| {                           │
  │      handler_fn(&doc, &params) })                             │
  │  }) → fallback on panic                                       │
  │                                                                │
  │  Diagnostics pushed async via client.publish_diagnostics       │
  └────────────────────────────────────────────────────────────┘
```

### 2.2. Structures centrales

**`Document`** (document.rs) :

```rust
pub struct Document {
    pub rope: Rope,                           // ropey pour edits rapides
    pub version: i32,                         // version LSP
    pub report: Option<AnalysisReport>,       // dernier run pipeline
    pub last_good_analysis: Option<Analysis>, // sécurité UX pendant erreurs
}
```

La séparation `report` (la plus récente, peut contenir des erreurs) et
`last_good_analysis` (dernier état où sema a réussi) est un pattern
**élégant** pour garder hover/completion fonctionnels pendant que
l'utilisateur tape.

**`AnalysisReport`** (analysis.rs) :

```rust
pub struct AnalysisReport {
    pub source_map: SourceMap,
    pub source_id: SourceId,
    pub lex_errors: Vec<LexError>,
    pub parse_errors: Vec<ParseError>,
    pub semantic_errors: Vec<SemanticError>,
    pub analysis: Option<Analysis>,  // Some iff every stage succeeded
}
```

Correct. Chaque stage contribue ses erreurs sans masquer les autres.

**`Analysis`** (analysis.rs) :

```rust
pub struct Analysis {
    pub hir: HirProgram,
    pub span_index: SpanIndex,   // byte offset → HirNodeId
}
```

La `SpanIndex` vient de `axle_sema` — **c'est la clé qui rend hover /
goto / refs / rename possibles**. Tous les handlers partent d'un
`Position` LSP, le convertissent en byte offset, puis
`span_index.smallest_enclosing(source, offset)` donne l'`HirNodeId`
cible. Pattern solide.

### 2.3. Capabilities déclarées

Dans `server.rs::initialize` :

| Capability | Option | Note |
|---|---|---|
| `textDocumentSync` | `FULL` | Simple, cohérent avec le niveau MVP. |
| `hoverProvider` | ✅ | |
| `definitionProvider` | ✅ | |
| `documentSymbolProvider` | ✅ | |
| `completionProvider` | trigger `.` `:` | Déclaré mais pas utilisé (completion.rs ne discrimine pas). |
| `signatureHelpProvider` | trigger `(` `,` | |
| `referencesProvider` | ✅ | |
| `renameProvider` | `prepare_provider: true` | Déclaré mais prepare cassé (L-01). |
| `codeActionProvider` | Simple | Pas de `codeActionKinds` filtré — tous les handlers tirent. |
| `workspaceSymbolProvider` | ✅ | |
| `inlayHintProvider` | ✅ | |
| `semanticTokensProvider` | `full: true`, `range: false` | `range` ignoré intentionnellement. |

**Absents** (acceptables au niveau MVP) :
- `documentFormattingProvider` — formatter pas encore écrit
- `foldingRangeProvider` — OK sans, l'éditeur fallback sur heuristique
- `documentHighlightProvider` — pourrait facilement se dériver de `references`
- `callHierarchyProvider` — pas P0
- `typeHierarchyProvider` — pas P0
- `linkedEditingRangeProvider` — pas P0

### 2.4. Honnêteté du scope MVP

Le docstring de `lib.rs` liste **explicitement** ce qui est dedans et
dehors :

> What's deliberately absent and deferred to Phase 5 of the spec: the
> salsa incremental layer (every request re-runs the full pipeline
> today), error recovery in the parser (sema bails on the first error,
> though last_good_analysis keeps hover/completion alive while the user
> edits through a break), the VSCode extension, and a source-formatter
> crate.

Cette clarté est **le principal différentiateur vs sema/codegen**. Si
l'auteur avait été aussi honnête côté codegen, on ne découvrirait pas
les bugs silencieux lors d'un audit.

---

## 3. Bugs critiques

Ces trois bugs sont visibles à la première utilisation réelle du LSP.
Ils n'empêchent pas le serveur de démarrer, mais dégradent l'expérience
utilisateur de façon immédiate.

### BUG-LSP-01 — `prepareRename` retourne systématiquement `None`

**Fichier** : `rename.rs:101-113`

```rust
fn identifier_at_node(
    _hir: &HirProgram,
    _node: HirNodeId,
    _rope: &ropey::Rope,
) -> Option<(axle_common::Span, String)> {
    // The HIR's classification doesn't store the raw identifier
    // string — we'd recover it by slicing the rope at the cursor's
    // word boundary. For L.P1 we keep the implementation simple and
    // let the server read the placeholder from the spec's
    // "Range" variant instead; revisit when multi-word identifiers
    // or underscores prove problematic.
    None
}
```

**Symptôme** : `prepareRename` est défini ligne 26-38 ainsi :

```rust
pub fn prepare(doc: &Document, position: Position) -> Option<PrepareRenameResponse> {
    let report = doc.report.as_ref()?;
    let analysis = report.analysis.as_ref()?;
    let offset = position_to_offset(&doc.rope, position)?;
    let node = analysis.span_index.smallest_enclosing(report.source_id, offset)?;
    let _target = classify_cursor(&analysis.hir, node)?;
    let (span, placeholder) = identifier_at_node(&analysis.hir, node, &doc.rope)?;  // ← toujours None
    let range = to_tower_range(report.source_map.span_to_lsp_range(span)?);
    Some(PrepareRenameResponse::RangeWithPlaceholder { range, placeholder })
}
```

Le `?` sur `identifier_at_node(...)?` court-circuite systématiquement
vers `None`. **`prepare` retourne toujours `None`**, même sur des
locaux / paramètres / fonctions parfaitement renommables.

**Conséquence utilisateur** : les éditeurs qui respectent le LSP (VSCode,
Helix, Zed) demandent `prepareRename` avant d'afficher la UI de rename.
Recevoir `None` leur dit « ce symbole n'est pas renommable ». L'option
« Rename Symbol » du menu contextuel est grisée. **La fonctionnalité
rename n'est donc pas accessible depuis VSCode**, alors que le handler
`rename::rename` fonctionne parfaitement (les tests `p1.rs` le
prouvent).

**Preuve par les tests** : un seul test `prepare_rename_none_on_nothing_under_cursor`
ne vérifie que le cas négatif. Aucun test positif du style
« prepareRename sur un local retourne Some(Range) ». Sans test positif,
le bug est invisible.

**Impact** : **bloquant pour rename en UI**.

**Correctif minimal** :

```rust
fn identifier_at_node(
    hir: &HirProgram,
    node: HirNodeId,
    rope: &ropey::Rope,
) -> Option<(axle_common::Span, String)> {
    // Find the expression carrying this node id.
    let expr = super::hover::find_expr(hir, node)?;

    // Pull the identifier text from the rope using the expression span.
    let start = expr.span.start as usize;
    let end = expr.span.end as usize;
    let slice = rope.byte_slice(start..end).to_string();

    // For local/param/function refs, `slice` is already the identifier.
    // For calls like `add(1,2)` we want only `add` — the expression
    // span covers the whole call. Narrow it to the first identifier
    // token.
    let ident = slice.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect::<String>();
    if ident.is_empty() {
        return None;
    }

    let narrowed = axle_common::Span::with_source(
        expr.span.source,
        expr.span.start,
        expr.span.start + ident.len() as u32,
    );
    Some((narrowed, ident))
}
```

**Test à ajouter** :

```rust
#[test]
fn prepare_rename_returns_range_on_renamable_local() {
    let src = "fn main() : i32 { let x = 1; return x; }";
    let doc = doc_with(src);
    // Position on the `x` in `return x` (col 36).
    let resp = rename::prepare(&doc, Position::new(0, 36))
        .expect("prepareRename must succeed on a local reference");
    match resp {
        PrepareRenameResponse::RangeWithPlaceholder { placeholder, .. } => {
            assert_eq!(placeholder, "x");
        }
        other => panic!("expected RangeWithPlaceholder, got {:?}", other),
    }
}
```

**Effort estimé** : 30 minutes (implem + 2 tests).

---

### BUG-LSP-02 — `signatureHelp` sur méthode : toujours la première méthode de la classe

**Fichier** : `signature_help.rs:99-110`

```rust
HirCallTarget::Method { class, .. } => {
    let (_, def) = hir.types.get(class.0 as usize)?;
    let methods = match def {
        axle_hir::HirTypeDef::Class { methods, .. } => methods,
        _ => return None,
    };
    // Pick the first method — insufficient to disambiguate
    // overloads (not a concept in Axle yet), but correct for
    // every single-method access. A richer implementation
    // would match on the argument count.
    methods.first().and_then(|&mid| hir.functions.get(mid.0 as usize))
}
```

**Symptôme** : le pattern destructure `Method { class, .. }` — le `..`
ignore délibérément le champ `method: MethodId`. Le code prend ensuite
**toujours `methods.first()`**, c'est-à-dire la méthode déclarée en
premier dans la classe.

**Justification donnée dans le commentaire** : « insufficient to
disambiguate overloads (not a concept in Axle yet), but correct for
every single-method access ». **La justification est fausse** : le
problème n'a rien à voir avec les overloads, il concerne simplement
quelle méthode est appelée parmi plusieurs méthodes **différentes** de
la même classe.

**Exemple concret** :

```axle
class Counter {
    fn inc() : void { ... }    // méthode 0
    fn reset() : void { ... }  // méthode 1
    fn get() : i32 { ... }     // méthode 2
}

fn main() : void {
    let c : Counter = new Counter();
    c.get(|
        //  ^ curseur ici, attend signatureHelp
}
```

L'utilisateur appelle `c.get()`, mais signatureHelp affiche la signature
de `inc()` (première méthode). **Massive UX fail**. Toute classe avec
plus d'une méthode est affectée.

**Preuve par les tests** : le seul test `signature_help_renders_callee_signature_at_cursor`
teste un appel de fonction libre (`add(1, 2)`), jamais un appel de
méthode. `grep -n "signature.*method"` dans les tests revient vide.

**Impact** : **bloquant pour signature help sur OOP**.

**Correctif minimal** : déstructurer proprement et utiliser `method`.

```rust
HirCallTarget::Method { class, method } => {
    let (_, def) = hir.types.get(class.0 as usize)?;
    let methods = match def {
        axle_hir::HirTypeDef::Class { methods, .. } => methods,
        _ => return None,
    };
    // `methods` is a Vec<FunctionId>; `method: MethodId` indexes into
    // it (position in the declaration order). Resolve to the actual
    // function.
    let fn_id = methods.get(method.0 as usize)?;
    hir.functions.get(fn_id.0 as usize)
}
```

Note : la relation entre `MethodId` (index dans la liste des méthodes
de la classe) et `FunctionId` (index global des fonctions HIR) doit
être vérifiée. Si `MethodId` pointe directement vers `FunctionId`, c'est
encore plus simple. Regarder `axle_hir::ids` et la documentation de
`HirCallTarget::Method`.

**Test à ajouter** :

```rust
#[test]
fn signature_help_on_method_call_picks_the_right_method() {
    let src = "\
class Counter {
    fn inc() : void { }
    fn reset() : void { }
    fn get() : i32 { return 0; }
}
fn main() : void {
    let c : Counter = new Counter();
    c.get();
}
";
    let doc = doc_with(src);
    // Cursor inside `c.get(|)` — the opening paren of get().
    // Compute the byte offset of the `(` of `c.get(`.
    let pos = position_after(src, "c.get(");
    let sh = signature_help::signature_at(&doc, pos)
        .expect("signature help must fire on method call");
    let label = &sh.signatures[0].label;
    assert!(label.contains("get"), "expected `get` signature, got: {}", label);
    assert!(
        !label.contains("inc"),
        "should NOT show `inc` when calling `get` — regression of BUG-LSP-02"
    );
}
```

**Effort estimé** : 20 minutes (fix + test).

---

### BUG-LSP-03 — Positions LSP en byte offset au lieu d'UTF-16

**Fichier** : `conversions.rs:9-30`

```rust
//! **UTF-16 caveat.** The LSP spec mandates UTF-16 code-unit indexing
//! for `Position::character`. For now we treat it as a byte offset
//! within the line — correct for ASCII source, wrong for multi-byte
//! content. Revisit when Axle accepts non-ASCII identifiers or when
//! a test forces us to (see spec §16.4). Rolling out proper UTF-8
//! ↔ UTF-16 bookkeeping is a one-function change in this file.

pub fn position_to_offset(rope: &Rope, pos: Position) -> Option<u32> {
    let line = pos.line as usize;
    if line >= rope.len_lines() {
        return None;
    }
    let line_start = rope.line_to_byte(line);
    let raw = line_start.checked_add(pos.character as usize)?;  // ← byte offset = UTF-16 assumé
    u32::try_from(raw).ok()
}
```

**Symptôme** : le spec LSP dit explicitement que `Position.character`
est un **offset en code units UTF-16** dans la ligne. L'implémentation
courante le traite comme un offset en bytes UTF-8.

Tant que le source est pur ASCII, les deux représentations coïncident.
Mais dès qu'un caractère multi-byte apparaît :

| Caractère | UTF-8 bytes | UTF-16 code units |
|---|---|---|
| `a` | 1 | 1 |
| `é` | 2 | 1 |
| `好` | 3 | 1 |
| `𝕏` (ou emoji `😀`) | 4 | 2 |

**Exemple concret** : fichier avec une string contenant un emoji :

```axle
fn greet() : void {
    let msg = "👋 Hello";
    //         ^ emoji, 4 bytes en UTF-8, 2 code units en UTF-16
    println(msg);
}
```

Quand l'utilisateur place le curseur après `println(`, VSCode envoie
`Position { line: 2, character: 12 }` (12 code units UTF-16 sur la
ligne). Le handler calcule `line_start + 12` en bytes, mais la ligne
commence par `    println(` (12 bytes ASCII), donc `line_start + 12`
pointe après `(`. OK dans ce cas.

Mais si le curseur est à l'intérieur de `msg` (ligne contenant l'emoji)
à un point après l'emoji, le décompte UTF-16 diffère du byte offset de
2 (l'emoji compte 2 UTF-16 pour 4 UTF-8) — chaque appel à hover / goto /
rename atterrit à une position **décalée** dans le rope. Le
`smallest_enclosing` renvoie un node différent de celui sous le curseur
visuel.

**Symptôme observable** :
- Hover affiche le type d'une expression voisine.
- Goto-def saute au mauvais symbole.
- Rename édite les mauvais caractères.
- Semantic tokens sont décalés pour toute la fin de ligne.

**Impact** : **critique pour tout code en langue non-anglaise**, et pour
tout code contenant des strings avec des emoji / caractères spéciaux
(ce qui inclut l'immense majorité du code moderne).

**Correctif** : `ropey` fournit `utf16_cu_to_char` et
`char_to_utf16_cu`. Il faut convertir correctement :

```rust
pub fn position_to_offset(rope: &Rope, pos: Position) -> Option<u32> {
    let line = pos.line as usize;
    if line >= rope.len_lines() {
        return None;
    }

    // 1. Locate the start of the line in character index.
    let line_start_char = rope.line_to_char(line);

    // 2. The LSP character is a UTF-16 code unit offset within the
    //    line. Translate it back to a char index via the rope's
    //    line-local utf16 index.
    let line_slice = rope.line(line);
    let char_offset_in_line =
        line_slice.utf16_cu_to_char(pos.character as usize);

    let total_char = line_start_char + char_offset_in_line;
    let byte = rope.char_to_byte(total_char);
    u32::try_from(byte).ok()
}
```

Et côté **sortie**, `SourceMap::span_to_lsp_range` (dans `axle_common`)
doit aussi convertir les byte offsets en UTF-16 code units pour
construire les `Position` renvoyées au client. C'est à vérifier dans
`axle_common::source` — le nom `LspRange` suggère que la conversion
existe, mais à confirmer.

**Tests à ajouter** :

```rust
#[test]
fn hover_after_emoji_lands_on_correct_node() {
    let src = "fn main() : void { let msg = \"👋 hi\"; let n = 42; }";
    let doc = doc_with(src);

    // Byte offset of `42`:
    //   "fn main() : void { let msg = \"👋 hi\"; let n = "
    //   UTF-16:             chars+1 per ASCII, +2 for 👋 (surrogate pair)
    // Compute UTF-16 char offset where `42` starts:
    //   count of UTF-16 code units in `fn main() : void { let msg = "👋 hi"; let n = `
    //   = 44 (ASCII) + 2 (surrogate) - 1 (emoji byte lengh) ... easier:
    //   manually written: 46.
    let pos = Position::new(0, 46);  // UTF-16 offset to `42`
    let h = hover::hover_at(&doc, pos).expect("hover must resolve past emoji");
    let text = match h.contents {
        HoverContents::Markup(m) => m.value,
        _ => panic!(),
    };
    assert!(text.contains("i32"), "hover should land on 42 (i32), got: {}", text);
}
```

**Effort estimé** : 2-3 heures (conversion input + sortie + tests
unitaires sur `conversions.rs` + tests d'intégration avec caractères
multi-byte + vérification `axle_common::SourceMap`).

---

## 4. Bugs majeurs

Ceux-ci dégradent l'expérience sans la bloquer, ou sont des anti-patterns
qui vont casser à la moindre évolution du reste du compilateur.

### BUG-LSP-04 — `active_param_index` constant = `args.len() - 1`

**Fichier** : `signature_help.rs:115-122`

```rust
fn active_param_index(call: &HirCallExpr, _cursor: u32) -> u32 {
    // No byte-level tracking of commas post-parse; approximate with
    // the number of already-emitted args whose span ends before the
    // cursor. Falls back to 0 when arg spans don't order cleanly.
    // A richer implementation would parse the text directly to
    // count commas between the opening `(` and the cursor.
    call.args.len().saturating_sub(1) as u32
}
```

**Symptôme** : le commentaire dit que le code « approximate with the
number of already-emitted args whose span ends before the cursor ».
**Le code ne fait pas ce qu'il dit**. Il retourne purement et simplement
`args.len() - 1`, ignorant le curseur.

**Conséquence** : si l'utilisateur tape `f(|1, 2, 3)` (curseur au tout
début), `active_parameter` est quand même `2` (index du dernier arg
déjà parsé). Si l'utilisateur tape `f(1, |2, 3)`, `active_parameter`
est toujours `2`. L'highlight ne suit jamais la position du curseur.

**Conséquence UX** : le client VSCode affiche systématiquement **le
dernier paramètre** en surbrillance, quelle que soit la position du
curseur dans la liste d'arguments.

**Correctif** :

```rust
fn active_param_index(call: &HirCallExpr, cursor: u32) -> u32 {
    // Count how many args have ended strictly before the cursor.
    // The arg currently being typed is the one whose span starts
    // before the cursor but hasn't ended yet; its index is the
    // count of args that have already ended.
    let mut idx = 0u32;
    for arg in &call.args {
        if arg.span.end <= cursor {
            idx += 1;
        } else {
            break;
        }
    }
    idx.min(call.args.len().saturating_sub(1).max(0) as u32)
}
```

Plus robuste : lire le source entre la `(` et le curseur et compter les
virgules au niveau 0 (pour ignorer les virgules dans des appels
imbriqués). Mais la version ci-dessus est déjà nettement meilleure.

**Test à ajouter** :

```rust
#[test]
fn signature_help_active_param_follows_cursor() {
    let src = "\
fn three(a: i32, b: i32, c: i32) : i32 { return a + b + c; }
fn main() : i32 { return three(1, 2, 3); }
";
    let doc = doc_with(src);

    // Cursor on `1` → active_parameter = 0.
    // Cursor on `2` → active_parameter = 1.
    // Cursor on `3` → active_parameter = 2.
    let p1 = position_of_first(src, "1)");  // substring-based helper
    let p2 = position_of_first(src, "2,");
    let p3 = position_of_first(src, "3)");

    let sh1 = signature_help::signature_at(&doc, p1).unwrap();
    let sh2 = signature_help::signature_at(&doc, p2).unwrap();
    let sh3 = signature_help::signature_at(&doc, p3).unwrap();

    assert_eq!(sh1.active_parameter, Some(0));
    assert_eq!(sh2.active_parameter, Some(1));
    assert_eq!(sh3.active_parameter, Some(2));
}
```

**Effort estimé** : 45 minutes.

---

### BUG-LSP-05 — Pas de debounce sur `reanalyze`

**Fichier** : `server.rs:52-73` + `did_change` ligne 163-173

```rust
async fn did_change(&self, params: DidChangeTextDocumentParams) {
    let uri = params.text_document.uri.clone();
    let version = params.text_document.version;
    if let Some(change) = params.content_changes.into_iter().next_back() {
        if let Some(mut d) = self.documents.get_mut(&uri) {
            d.replace_all(&change.text, version);
        }
    }
    self.reanalyze(uri).await;  // ← bloque jusqu'à la fin de la pipeline
}
```

**Symptôme** : chaque frappe clavier déclenche `reanalyze`, qui re-tokenize,
re-parse, re-sema le document entier. Pour un fichier de 100 lignes,
~5-20 ms. Pour 1000 lignes, peut dépasser 100 ms. Pour 5 000+ lignes,
la frappe devient clairement laggy.

Par ailleurs, `did_change` est `async` mais la méthode **attend** la fin
de `reanalyze` avant de rendre la main. tower-lsp serialize les
notifications d'un même document, donc une rafale de 10 frappes
sérialise 10 re-analyses complètes.

**Conséquence** : latence perçue proportionnelle à la taille du fichier.
L'utilisateur voit un délai entre frappe et apparition du caractère
dans certains éditeurs.

**Correctif — solution simple (recommandée pour MVP)** : debounce par
document via un generation counter.

```rust
pub struct AxleLanguageServer {
    pub client: Client,
    pub documents: DashMap<Url, Document>,
    pub reanalyze_gen: Arc<DashMap<Url, u64>>,  // ← nouveau
}

async fn did_change(&self, params: DidChangeTextDocumentParams) {
    let uri = params.text_document.uri.clone();
    let version = params.text_document.version;
    if let Some(change) = params.content_changes.into_iter().next_back() {
        if let Some(mut d) = self.documents.get_mut(&uri) {
            d.replace_all(&change.text, version);
        }
    }

    // Bump the gen, then wait a debounce window. If another change
    // lands in that window it will bump again; we only re-analyse
    // when ours is still the latest.
    let my_gen = {
        let mut g = self.reanalyze_gen.entry(uri.clone()).or_insert(0);
        *g += 1;
        *g
    };
    let uri2 = uri.clone();
    let gens = self.reanalyze_gen.clone();
    let this = self.clone();  // AxleLanguageServer must be Clone (Arc inside)
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        if gens.get(&uri2).map(|g| *g).unwrap_or(0) == my_gen {
            this.reanalyze(uri2).await;
        }
    });
}
```

Cela signifie que `AxleLanguageServer` doit être `Clone`, c'est-à-dire
ses champs doivent être `Arc<T>` — `DashMap` l'est déjà derrière
l'Arc interne, `Client` est Clone. Restructuration minime.

**Alternative plus propre** : utiliser un `mpsc::channel` par document et
un worker qui consomme — mais overkill pour un MVP.

**Effort estimé** : 1 heure (debounce simple + tests d'intégration
non-régression).

---

### BUG-LSP-06 — `inlay_hints::build_hint::find('=')` matche aussi `=>`

**Fichier** : `inlay_hints.rs:95-97`

```rust
let snippet = rope_slice(rope, stmt_span.start, stmt_span.end)?;
let eq_off = snippet.find('=')?;
let anchor_byte = stmt_span.start + u32::try_from(eq_off).unwrap_or(0);
```

**Symptôme** : `find('=')` retourne la position du **premier** `=` dans
le snippet. Mais `=` apparaît dans :
- `==` (comparateur)
- `!=` (comparateur)
- `<=` (comparateur)
- `>=` (comparateur)
- `=>` (flèche de lambda, rust-style)
- `=` (vraie assignation)

Si le RHS contient un `=>` avant l'`=` final, c'est le `=>` qui est
trouvé (il commence par `=`). Exemple :

```axle
let f = (x: i32) => x + 1;
//    ^ vrai `=` à la position 6
//           ^ premier `=` trouvé par find — celui de `=>`
```

**Symptôme observable** : l'inlay hint `: T` est placé **au milieu** du
`=>` du lambda, pas avant le `=` de l'assignation, résultat : `let f (:
fn(i32):i32 )> x + 1;` — rendu visuel corrompu.

**Correctif** : scanner les `=` en excluant ceux qui font partie d'un
opérateur composé.

```rust
fn find_assignment_eq(snippet: &str) -> Option<usize> {
    let bytes = snippet.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] != b'=' {
            continue;
        }
        // Skip `==`, `!=`, `<=`, `>=`.
        if i + 1 < bytes.len() && bytes[i + 1] == b'=' {
            continue;  // this is the first `=` of `==`
        }
        if i > 0 {
            let prev = bytes[i - 1];
            if matches!(prev, b'!' | b'<' | b'>' | b'=') {
                continue;  // `!=`, `<=`, `>=`, or second `=` of `==`
            }
        }
        // Skip `=>`.
        if i + 1 < bytes.len() && bytes[i + 1] == b'>' {
            continue;
        }
        return Some(i);
    }
    None
}
```

Attention : ne gère pas un `=` dans une string literal (`let x = "a=b";`).
Pour cela il faudrait tokenizer proprement, mais `let x = "a=b";`
fonctionne par coïncidence car `find` s'arrête au premier `=` qui est
celui de l'assignation (avant la string). Le cas qui **échouerait**
est `let x = f("a") == b;` — `==` serait trouvé en premier. Le fix
ci-dessus le gère.

Encore plus propre : parser les tokens du rope, trouver le `=` au
niveau top de la statement, mais c'est un demi-token scanner. Le fix
ci-dessus est suffisant pour 99% des cas.

**Bonus** : ligne 104-105 de `inlay_hints.rs` contient un dead code
`let _ = pos;`. Supprimer pendant le fix.

**Test à ajouter** :

```rust
#[test]
fn inlay_hint_lambda_init_anchors_before_equals_not_arrow() {
    let src = "fn main() : void { let f = (x: i32) => x + 1; }";
    let doc = doc_with(src);
    let range = Range {
        start: Position::new(0, 0),
        end: Position::new(1, 0),
    };
    let hints = inlay_hints::hints_in_range(&doc, range);
    assert_eq!(hints.len(), 1);
    // The `=` of the let starts at col 25 (0-indexed). The `=>` starts
    // at col 37. The hint must anchor at col 25, not 37.
    assert_eq!(hints[0].position.character, 25);
}
```

**Effort estimé** : 30 minutes.

---

### BUG-LSP-07 — `code_actions` couplé au format du message d'erreur

**Fichier** : `code_actions.rs:83-89`

```rust
fn parse_undefined_name(message: &str) -> Option<String> {
    // `SemanticError::undefined_variable` formats as "Undefined variable: NAME".
    message
        .split_once("Undefined variable:")
        .map(|(_, n)| n.trim().trim_end_matches('\'').trim_start_matches('\'').to_string())
        .filter(|s| !s.is_empty())
}
```

**Symptôme** : le handler de code action dépend de la **chaîne
littérale** `"Undefined variable:"` présente dans le message formaté de
`SemanticError`. Si un refactoring de `axle_sema::error` change le
wording (ex: `"Undefined variable"` → `"Unresolved identifier"`, ou
localisation i18n), toutes les code actions E0002 cessent
silencieusement de fonctionner — aucun test n'échoue, juste plus de
quick-fix.

**Anti-pattern classique** : données structurées transmises en chaîne
formatée puis re-parsées.

**Correctif** : utiliser le champ `Diagnostic.data` prévu par le LSP
pour transmettre des données opaques entre le serveur et ses handlers.

```rust
// dans diagnostics.rs, enrichir semantic_to_diagnostic:
fn semantic_to_diagnostic(e: &SemanticError, report: &AnalysisReport) -> Diagnostic {
    let data = match e.code {
        ErrorCode::E0002 => {
            // Extract the identifier name from the SemanticError itself.
            // If SemanticError doesn't carry it, add a `context: HashMap`
            // field to SemanticError. For now use the existing split.
            e.undefined_name
                .as_ref()
                .map(|n| serde_json::json!({ "kind": "undefined_variable", "name": n }))
        }
        _ => None,
    };
    Diagnostic { /* ... */ data, /* ... */ }
}

// dans code_actions.rs:
fn parse_undefined_name(diag: &Diagnostic) -> Option<String> {
    let data = diag.data.as_ref()?;
    let obj = data.as_object()?;
    if obj.get("kind")?.as_str()? != "undefined_variable" {
        return None;
    }
    obj.get("name")?.as_str().map(String::from)
}
```

Cela demande de faire évoluer `SemanticError` pour porter les données
structurées au lieu de se reposer sur le formatage. Passer par `data`
est **la façon LSP-canonique** de faire.

**Effort estimé** : 1-2 heures (toucher à `axle_sema::error`).

---

### BUG-LSP-08 — `workspace_symbols::MAX_RESULTS` appliqué par document

**Fichier** : `workspace_symbols.rs:18-37`

```rust
pub fn search(documents: &DashMap<Url, Document>, query: &str) -> Vec<SymbolInformation> {
    let mut out = Vec::new();
    let needle = query.to_lowercase();
    for entry in documents.iter() {
        // ...
        collect_symbols(uri, &analysis.hir, &report.source_map, &needle, &mut out);
        if out.len() >= MAX_RESULTS {
            out.truncate(MAX_RESULTS);
            return out;  // ← return après le premier document qui dépasse
        }
    }
    out
}
```

**Symptôme** : la limite `MAX_RESULTS = 200` est testée **après chaque
document**. Si le premier document traité produit 200+ matches, les
autres documents sont ignorés. L'ordre d'itération de `DashMap` n'est
pas déterministe, donc les symboles manquants changent entre appels.

**Conséquence** : l'utilisateur peut ne jamais voir un symbole d'un
document particulier, dépendant de l'ordre d'itération.

**Correctif** : collecter tous les symboles, trier par pertinence
(longueur, exact match first), puis truncate.

```rust
pub fn search(documents: &DashMap<Url, Document>, query: &str) -> Vec<SymbolInformation> {
    let needle = query.to_lowercase();
    let mut all = Vec::new();
    for entry in documents.iter() {
        let uri = entry.key();
        let doc = entry.value();
        let Some(report) = &doc.report else { continue };
        let Some(analysis) = &report.analysis else { continue };
        collect_symbols(uri, &analysis.hir, &report.source_map, &needle, &mut all);
    }

    // Rank: exact match > prefix match > substring match,
    // then alphabetical within each bucket.
    all.sort_by_key(|s| {
        let low = s.name.to_lowercase();
        let exact = low != needle;
        let prefix = !low.starts_with(&needle);
        (exact, prefix, s.name.clone())
    });

    all.truncate(MAX_RESULTS);
    all
}
```

**Effort estimé** : 20 minutes.

---

### BUG-LSP-09 — `workspace_symbols::matches` n'est pas fuzzy

**Fichier** : `workspace_symbols.rs:101-106`

```rust
fn matches(name: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    name.to_lowercase().contains(needle)
}
```

**Symptôme** : le commentaire du module (ligne 3) et `lib.rs` ligne 30
disent « fuzzy-filtered » et « fuzzy-filtered symbols across every open
document ». **La réalité** : simple `contains` case-insensitive. Pas du
fuzzy.

Conséquence : taper `pnt` ne matche pas `Point`. Taper `hm` ne matche
pas `HashMap`. Les utilisateurs habitués au comportement fuzzy (à la
fzf) sont surpris.

**Correctif** : implémenter un vrai matcher par subsequence.

```rust
fn matches_fuzzy(name: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let name_lower = name.to_lowercase();
    let mut name_chars = name_lower.chars();
    for c in needle.chars() {
        loop {
            match name_chars.next() {
                Some(nc) if nc == c => break,
                Some(_) => continue,
                None => return false,
            }
        }
    }
    true
}
```

C'est suffisant pour un fuzzy de base. Les vrais matchers (skim,
fuzzaldrin) pèsent la position des matches, les matchs consécutifs, les
frontières de mot, etc. — overkill pour le MVP, mais le `contains`
actuel est clairement insuffisant vs la promesse du commentaire.

**Alternative** : changer le commentaire pour refléter la réalité (« Case
insensitive substring match ») et assumer la limitation. C'est honnête,
mais moins utile.

**Effort estimé** : 30 minutes pour la version subsequence, 2 h pour
un ranker pesé.

---

## 5. Bugs mineurs

Ceux-ci ne gênent pas l'utilisation quotidienne, mais sont des dettes
techniques à retirer lors d'un polish.

### BUG-LSP-10 — `inlay_hints.rs:104` dead code

```rust
let range_start = to_tower_range(source_map.span_to_lsp_range(anchor_span)?).start;
// Position must point at the `=` so the hint renders just before it.
let _ = pos;  // ← pos est calculé ligne 100 puis jeté ici
```

Ligne 100 calcule `pos`, ligne 103 recalcule la même chose dans
`range_start`, ligne 105 lance `let _ = pos;` pour éviter le warning
unused. **Une des deux lignes est inutile**. Supprimer `pos` et garder
`range_start`.

**Effort** : 1 minute.

---

### BUG-LSP-11 — Types sans span primaire

**Fichier** : `goto.rs:85-99`

```rust
fn type_span(id: TypeId, hir: &HirProgram) -> Option<Span> {
    // Type definitions don't carry an explicit span today — lean on
    // the first method's span for classes, or the first field's span
    // for structs. Returning `None` is acceptable when neither is
    // available.
    let (_, def) = hir.types.get(id.0 as usize)?;
    match def {
        HirTypeDef::Class { methods, .. } => methods
            .first()
            .and_then(|&mid| hir.functions.get(mid.0 as usize).map(|f| f.span)),
        HirTypeDef::Struct { fields, .. } => fields.first().map(|f| f.span),
        /* ... */
    }
}
```

**Symptôme** : goto-def sur le nom d'une classe saute à la première
méthode (pas au mot-clé `class`), goto-def sur un struct saute au
premier champ. Déroutant pour l'utilisateur.

**Correctif** : ajouter un champ `span: Span` à `HirTypeDef::*`. Impact
dans `axle_hir` + `axle_sema::hir_builder::type_def` (populer ce champ
lors de la conversion AST → HIR).

**Effort** : 1 heure (modification HIR + populer + ajuster goto/refs/
document_symbols/workspace_symbols).

**Même pattern** dans `document_symbols.rs:156-167::class_span` et
`workspace_symbols.rs:108-123::first_span` — tous trois disparaîtront
avec le fix.

---

### BUG-LSP-12 — Méthodes, champs, types non navigables en références

**Fichier** : `references.rs:91-98`

```rust
HirExprKind::Call(call) => match call.target {
    HirCallTarget::Function(fid) => Some(RefTarget::Function(fid)),
    HirCallTarget::Method { .. }
    | HirCallTarget::Builtin(_)
    | HirCallTarget::Constructor(_)
    | HirCallTarget::Lambda(_)
    | HirCallTarget::Import(_) => None,
},
_ => None,
```

**Symptôme** : `findAllReferences` sur le nom d'une méthode, d'un champ
ou d'une classe retourne `None`. Seuls locals, params, et fonctions
top-level sont navigables. Limite documentée dans `lib.rs` (« no
methods/fields/types support in references »), mais reste une
limitation UX notable.

**Correctif** :
- Ajouter `RefTarget::Method { class, method }`, `Field { class, index }`,
  `Type(TypeId)`.
- Étendre le `Collector::visit_expr` pour matcher sur
  `HirExprKind::Field`, `Call(Method)`, `StructInit`, `ScopedPath`.

**Effort** : 2-3 heures.

---

### BUG-LSP-13 — `completion` sans locals in-scope ni contexte `.`/`::`

**Fichier** : `completion.rs`

Documenté ligne 3-6 :
> L.3 baseline: merge three fixed sources into a single list,
> regardless of cursor context. Context-aware filtering (member
> access after `.`, scoped path after `::`, etc.) lives in a future
> phase once the HIR carries enough cursor-adjacent info.

Et tout le body de la fonction courante n'est pas inspecté pour
proposer les locals/params visibles au point d'édition. Les triggers
`.` et `:` sont configurés mais le handler les ignore.

**Symptôme** :
- Dans un body `fn f() { let x = 1; let y = | }`, `y`'s completion
  ne propose pas `x`.
- Après `obj.`, la completion propose toutes les fonctions/types/
  keywords au lieu des membres de `obj`.

**Correctif** :
- Pour locals in-scope : accepter `Position` en paramètre, trouver le
  `HirFunction` englobant, extraire ses `locals` et `params` avec une
  span qui inclut le curseur.
- Pour `.` / `::` : lire le caractère avant le curseur (ou le
  `trigger_character`), si `.`, restreindre aux `Field` de la classe
  du receiver (demande de lower l'expression à gauche du `.`) ; si
  `::`, restreindre aux variants de l'enum ou aux exports du module
  à gauche.

**Effort** : 1 jour pour locals in-scope + member access. Context-aware
sur `obj.` demande d'analyser le fragment à gauche (parser partiel)
— non trivial sans salsa.

**Priorité** : moyenne. Le MVP fonctionne, mais la completion est
visiblement bête.

---

### BUG-LSP-14 — `document.rs` commentaire de `replace_all` trompeur

**Fichier** : `document.rs:41-53`

```rust
/// Full-document replacement (sync kind FULL — see server.rs).
///
/// Clears `report` but intentionally keeps `last_good_analysis`:
/// the old HIR's byte offsets no longer match the new rope, but
/// its symbol *names* are still useful for handlers like code
/// actions that suggest closest matches. /* ... */
pub fn replace_all(&mut self, text: &str, version: i32) {
    self.rope = Rope::from_str(text);
    self.version = version;
    self.report = None;
    // ← last_good_analysis n'est pas mentionné du tout
}
```

Le commentaire dit « intentionally keeps last_good_analysis ». Le code
**ne fait rien** à `last_good_analysis` — c'est un no-op implicite.
Techniquement correct (le champ est inchangé), mais trompeur : à la
lecture, on pense que le code explicitement préserve, alors qu'il ne
touche simplement pas au champ.

**Correctif** : soit une ligne explicite

```rust
pub fn replace_all(&mut self, text: &str, version: i32) {
    self.rope = Rope::from_str(text);
    self.version = version;
    self.report = None;
    // last_good_analysis is intentionally NOT cleared — see docstring.
}
```

soit clarifier le docstring :

```rust
/// Replaces rope + version + clears `report`. `last_good_analysis` is
/// left untouched (by omission) so that code actions can keep
/// suggesting based on the old HIR's symbol names. Its byte offsets
/// are stale after this call.
```

**Effort** : 2 minutes.

---

### BUG-LSP-15 — Race théorique DashMap dans `reanalyze`

**Fichier** : `server.rs:52-73`

```rust
async fn reanalyze(&self, uri: Url) {
    let (text, path) = match self.documents.get(&uri) {  // ← lecture 1
        Some(d) => (d.text(), uri.path().to_string()),
        None => return,
    };

    let report = analyze_once(&text, &path);
    let diagnostics = diagnostics::collect(&report);
    let version = self.documents.get(&uri).map(|d| d.version);  // ← lecture 2
    let new_good = report.analysis.clone();

    if let Some(mut d) = self.documents.get_mut(&uri) {  // ← lecture 3 + write
        if let Some(good) = new_good {
            d.last_good_analysis = Some(good);
        }
        d.report = Some(report);
    }

    self.client
        .publish_diagnostics(uri, diagnostics, version)
        .await;
}
```

**Scénario** :
1. Thread A lit `text` et `version=5` (lectures 1 + 2)
2. Thread A commence `analyze_once` (lent)
3. Thread B (`did_change` plus récent) prend le `get_mut`, écrit
   `rope/text/version=6`
4. Thread A finit son `analyze_once` sur le texte v5
5. Thread A écrit `report = analyze_v5_result` et publie `version=5`
   dans `publish_diagnostics`

Résultat : le client reçoit des diagnostics marqués `v5` sur le texte
qui est déjà `v6`. VSCode peut les rejeter (si il détecte une version
désynchronisée) ou les afficher mal placés.

**Probabilité** : faible (le debounce proposé dans BUG-LSP-05 élimine
en pratique cette race), mais théoriquement possible.

**Correctif** : associer un `Mutex<()>` par document qui sérialise les
`reanalyze` concurrents, ou passer par le debounce (fix de BUG-LSP-05
qui garantit qu'un seul `reanalyze` tourne à la fois par document).

**Effort** : 0 si BUG-LSP-05 est fixé (le debounce résout ça en
passant) ; 30 min sinon.

---

### BUG-LSP-16 — `semantic_tokens` classification incomplète

**Fichier** : `semantic_tokens.rs:88-113`

```rust
match &expr.kind {
    HirExprKind::Local(_) => self.push(expr.span, T_VARIABLE),
    HirExprKind::Param(_) => self.push(expr.span, T_PARAMETER),
    HirExprKind::Field(_) => self.push(expr.span, T_PROPERTY),
    HirExprKind::Call(call) => match call.target { /* ... */ },
    HirExprKind::StringLiteral(_) => self.push(expr.span, T_STRING),
    HirExprKind::IntLiteral(_) | HirExprKind::FloatLiteral(_) => {
        self.push(expr.span, T_NUMBER)
    }
    HirExprKind::StructInit(_) => self.push(expr.span, T_TYPE),
    _ => {}  // ← tous les autres variants, y compris ScopedPath, This, BoolLiteral, NullLiteral
}
```

Manquent :
- `BoolLiteral` → T_NUMBER ou nouveau T_KEYWORD (`true` / `false`)
- `CharLiteral` → T_NUMBER ou T_STRING
- `NullLiteral` → T_KEYWORD
- `This` → T_PARAMETER ou T_KEYWORD
- `ScopedPath` → T_ENUM_MEMBER (absent du legend, à ajouter)
- `Lambda` → T_KEYWORD sur le `=>`, T_PARAMETER sur les params
- `HeapAlloc` → T_TYPE sur le nom de la classe (comme StructInit)

**Correctif** : ajouter des arms. Si T_ENUM_MEMBER manque dans le
legend, l'ajouter + bump l'index.

**Effort** : 30 minutes.

---

## 6. Couverture des tests

### 6.1. Tests présents vs bugs attrapés

| Handler | Tests | Bugs critiques attrapés |
|---|---|---|
| hover | 2 (ok + none-outside) | — |
| goto | 1 (local resolve) | — |
| documentSymbol | 1 | — |
| completion | 1 (merged sources) | — |
| diagnostics | 1 (range) | — |
| signatureHelp | 2 (fn + outside) | **BUG-LSP-02 non attrapé** (aucun test Method) |
| references | 2 (local + fn) | — |
| rename | 3 (ok + invalid ident + prepare-none) | **BUG-LSP-01 non attrapé** (pas de test prepare positif) |
| inlay hints | 2 (emit + range filter) | **BUG-LSP-06 non attrapé** (pas de test lambda) |
| semantic tokens | 2 (non-empty + legend) | — |
| code actions | 2 (E0002 + no-diag) | — |
| workspace/symbol | 3 (across docs + filter + empty) | **BUG-LSP-08 non attrapé** (pas de test > 200 résultats) |

**Pattern** : 3 des 9 bugs critiques/majeurs ne sont pas attrapés parce
que les tests **couvrent uniquement les chemins heureux et le
cas-null simple**. Pas de cas limite : méthode, lambda, UTF-8, beaucoup
de résultats.

### 6.2. Tests à ajouter (regression coverage)

Un test minimum par bug, focalisé sur le scénario qui le met en
évidence :

```
- prepare_rename_returns_range_on_renamable_local       (BUG-LSP-01)
- signature_help_on_method_call_picks_the_right_method  (BUG-LSP-02)
- hover_after_emoji_lands_on_correct_node               (BUG-LSP-03)
- signature_help_active_param_follows_cursor            (BUG-LSP-04)
- reanalyze_debounces_successive_edits                  (BUG-LSP-05)
- inlay_hint_lambda_init_anchors_before_equals_not_arrow(BUG-LSP-06)
- code_action_works_after_error_format_change           (BUG-LSP-07)
- workspace_symbols_respects_global_cap                 (BUG-LSP-08)
- workspace_symbols_matches_subsequence                 (BUG-LSP-09)
```

### 6.3. Helpers de test manquants

Les tests actuels hardcodent les positions en comptant les caractères à
la main : `Position::new(0, 36)` avec un commentaire « the `x` at byte
36 ». Fragile. Un helper simple éliminerait cette fragilité :

```rust
fn position_of(src: &str, needle: &str) -> Position {
    let idx = src.find(needle).expect("needle not found");
    let line_start = src[..idx].rfind('\n').map_or(0, |p| p + 1);
    let line = src[..idx].matches('\n').count();
    Position::new(line as u32, (idx - line_start) as u32)
}

// Usage:
let pos = position_of(src, "x + 0");  // position sur le `x` dans `x + 0`
```

À mettre dans un `tests/common/mod.rs` ou un `#[cfg(test)]` util.

---

## 7. Points forts à préserver

Liste de ce qu'il ne faut **pas** toucher, même en refactorant :

### 7.1. Structure modulaire

1 module = 1 capability LSP. `server.rs` est un dispatcher mince qui ne
contient **aucune** logique métier. Préserver strictement cette règle.

### 7.2. Panic safety

`catch_unwind(AssertUnwindSafe(...))` sur chaque handler. Un bug dans
un handler ne doit jamais tuer le serveur entier. À tester sur la
moindre modification — ne pas retirer ces guards.

### 7.3. Fallback `last_good_analysis`

Le pattern où `Document` garde la dernière analyse qui a réussi, et où
certains handlers (code_actions notamment) l'utilisent pour continuer à
servir pendant que l'utilisateur tape à travers un état d'erreur, est
une **excellente décision UX**. À étendre aux autres handlers qui
peuvent tirer parti de noms de symboles sans positions :
- hover (pourrait afficher « le symbole X existait, son type était T »
  si le HIR courant échoue)
- completion (déjà correct)
- workspace_symbols (déjà lit `report`, pourrait basculer sur
  `last_good_analysis`)

### 7.4. Erreurs structurées de `rename`

Retourner `Err(Error { code: InvalidParams, message })` plutôt que
swallow dans `Ok(None)` est la bonne pratique LSP. À imiter dans
d'autres handlers qui aujourd'hui retournent `None` sur des erreurs de
logique (p.ex. BUG-LSP-01 pourrait lui aussi retourner une erreur
structurée plutôt que `None` silencieux).

### 7.5. Tracing `#[instrument]`

Toutes les méthodes async du `LanguageServer` sont instrumentées avec
`tracing::instrument`. Précieux pour debugger en prod (`RUST_LOG=axle_lsp=debug`).
Ne pas retirer.

### 7.6. `AnalysisReport::is_clean`

Petite méthode utilitaire, mais sémantiquement riche. À étendre avec
`has_only_warnings()`, `has_errors()` quand les severities seront
introduites.

### 7.7. Commentaires cite-le-spec

Style :
> See `.claude/docs/specs/12-TOOLING-LSP.md` §7-10 for the target
> architecture. Until that lands, re-running the full pipeline is fast
> enough for files under ~1 kLOC.

À imiter partout dans le projet. Aucun bug silencieux, chaque limitation
est reliée à un plan.

---

## 8. Plan de correction — 1 à 2 jours

### 8.1. Priorité 1 — bloquants (½ jour)

Objectif : rendre le LSP utilisable en production pour du code ASCII.

| Tâche | Bug | Effort | Dépendances |
|---|---|---|---|
| Fixer `prepareRename` | L-01 | 30 min | — |
| Fixer `signatureHelp` sur méthode | L-02 | 20 min | — |
| Fixer `active_param_index` | L-04 | 45 min | — |
| Ajouter 3 tests de régression | — | 45 min | — |
| Fixer `find('=')` pour lambdas | L-06 | 30 min | — |
| Supprimer dead code `let _ = pos` | L-10 | 1 min | — |
| Clarifier commentaire `replace_all` | L-14 | 2 min | — |

**Total** : ~3h. Après cette priorité, le LSP est fonctionnel sur
codebases ASCII sans bug visible.

### 8.2. Priorité 2 — critiques latents (½ jour)

Objectif : fermer les bugs latents qui cassent dès qu'un cas non-ASCII
ou gros fichier apparaît.

| Tâche | Bug | Effort |
|---|---|---|
| Implémenter conversion UTF-16 ↔ byte dans `conversions.rs` | L-03 | 2-3 h |
| Vérifier que `SourceMap::span_to_lsp_range` produit aussi de l'UTF-16 | L-03 | 30 min |
| Ajouter test hover/goto sur source avec emoji | L-03 | 30 min |
| Ajouter debounce 120 ms sur `reanalyze` | L-05 | 1 h |
| Vérifier qu'une rafale de 10 `did_change` produit 1 seul reanalyze | L-05 | 20 min |

**Total** : ~4-5 h. Après cette priorité, le LSP est utilisable sur
codebases internationales et fichiers de taille réaliste.

### 8.3. Priorité 3 — qualité de vie (½ jour)

Objectif : corriger les pattern UX approximatifs.

| Tâche | Bug | Effort |
|---|---|---|
| Global cap dans `workspace_symbols` | L-08 | 20 min |
| Subsequence matching dans `workspace_symbols` | L-09 | 30 min |
| `Diagnostic.data` pour code actions | L-07 | 1-2 h |
| Ajouter `span` à `HirTypeDef` + propager | L-11 | 1 h |
| Étendre `RefTarget` (methods, fields, types) | L-12 | 2-3 h |
| Classification semantic_tokens étendue | L-16 | 30 min |

**Total** : ~5-7 h. Après, le LSP a une UX solide sur les cas courants.

### 8.4. Priorité 4 — hors scope MVP (estimé mais non planifié)

| Tâche | Effort |
|---|---|
| Completion context-aware (`.`, `::`) | 1-2 jours |
| Completion locals in-scope | 1 jour |
| Vraie `try/catch` (→ dépend codegen) | 1-2 semaines |
| Salsa incremental layer | 2-4 semaines (spec §13) |
| Parser avec error recovery | 1-2 semaines |
| VSCode extension dédiée | 2-3 jours |
| Formatter | 2-3 semaines |

---

## 9. Extensions futures (hors scope MVP)

Non à implémenter maintenant, mais à planifier.

### 9.1. Salsa incremental

Transforme `analyze_once` en query `salsa::query_group`. Chaque keystroke
ne re-parse que le(s) fichier(s) modifié(s), et ne ré-exécute les
passes sema que sur les items invalidés. Gain de latence ×10 sur gros
fichiers.

**Prérequis** : le HIR doit devenir `Arc`-friendly (plus de `Clone`
massif). `SpanIndex` doit devenir une query dérivée, pas un champ.

**Complexité** : forte. Compter 2-4 semaines pour un LSP de taille
moyenne.

### 9.2. Parser avec error recovery

Aujourd'hui, un fichier avec un `{` mal placé en ligne 10 fait échouer
le parser. Les 1000 lignes d'en dessous n'ont plus de HIR → tous les
handlers basculent sur `last_good_analysis` (stale).

Un parser avec recovery produit un HIR partiel couvrant les sections
syntaxiquement correctes. VSCode (Rust-analyzer, TypeScript) fait ça
depuis longtemps.

**Complexité** : refactoring non trivial de `axle_parser` avec des
`SyntaxNode` tolérants aux erreurs.

### 9.3. `documentHighlight`

Capability facile à ajouter — c'est essentiellement `references` limité
au document courant. Déjà 80 % fait dans `references.rs`.

**Effort** : 1 heure.

### 9.4. `callHierarchy`

Sur un symbole, afficher qui l'appelle (incoming) et qui il appelle
(outgoing). Nécessite une réverse-map de tous les `Call` dans le HIR,
ce que la `SpanIndex` ne fait pas actuellement. Structure nouvelle,
mais simple.

**Effort** : 1 jour.

### 9.5. `selectionRange`

Permet d'étendre progressivement la sélection à l'expression englobante,
au statement, au block, à la fonction. Presque gratuit avec la
`SpanIndex`.

**Effort** : 2-3 heures.

### 9.6. Workspace indexing (file crawler)

Aujourd'hui, `workspace/symbol` ne connaît que les documents pour
lesquels un `didOpen` a été reçu. Un vrai crawler scanne
`./**.axle` au boot et maintient un index en background.

**Complexité** : moyenne. Spec §23.

---

## 10. Résumé exécutif

### 10.1. Les 3 bugs bloquants

| # | Fichier | Symptôme | Effort |
|---|---|---|---|
| L-01 | `rename.rs:101-113` | `prepareRename` toujours `None` → rename inaccessible en UI | 30 min |
| L-02 | `signature_help.rs:99-110` | Signature de méthode : toujours la première méthode de la classe | 20 min |
| L-03 | `conversions.rs:22-30` | Byte offset traité comme UTF-16 → casse tout code non-ASCII | 2-3 h |

### 10.2. Verdict d'ensemble

| Question | Réponse |
|---|---|
| Le LSP est-il abouti ? | **Oui pour un MVP 1-jour.** Tous les handlers P0+P1+P2 livrés, architecture propre. |
| Est-il production-ready ? | **Non.** 3 bugs bloquants visibles à la première utilisation. |
| Faut-il une refonte ? | **Non.** Les bugs sont localisés, pas structurels. 1 à 2 jours de polish suffisent. |
| Comment se compare-t-il à sema/codegen ? | **Très nettement meilleur.** Aucune sentinelle, aucune violation de spec documentée, commentaires honnêtes. |
| Quelles sont les dettes assumées ? | Pas de salsa (perf), pas de parser recovery (robustesse), pas de context-aware completion, pas d'index de workspace. Toutes documentées dans `lib.rs`. |

### 10.3. Recommandation d'ordre de travaux

1. **Semaine 1** — Priorités 1 + 2 du §8 (1 jour). LSP production-ready
   pour ASCII + internationalisation + fichiers moyens.
2. **Semaine 2** — Priorité 3 (½ jour). LSP avec UX solide.
3. **Plus tard** — Priorité 4 quand les priorités compiler (audit
   sema/codegen) seront avancées. Le LSP hérite automatiquement des
   corrections backend.

### 10.4. Fichiers à modifier (pour Priorités 1+2)

| Fichier | Lignes affectées | Nature |
|---|---|---|
| `rename.rs` | 101-113 | Implémenter `identifier_at_node` |
| `signature_help.rs` | 99-110, 115-122 | Destructurer `Method`, réécrire `active_param_index` |
| `conversions.rs` | tout le module | Conversion UTF-16 correcte |
| `inlay_hints.rs` | 95-97, 104-105 | Remplacer `find('=')`, supprimer dead code |
| `server.rs` | 52-73, 163-173 | Ajouter debounce dans `did_change` |
| `Cargo.toml` | — | `tokio::time` déjà présent |
| Tests nouveaux | `tests/p1.rs`, `tests/handlers.rs`, `tests/p2.rs` | 5 tests de régression |

### 10.5. Validation après corrections

Après les Priorités 1+2, un smoke test manuel :

1. Ouvrir un fichier `.axle` de ~200 lignes avec :
   - des classes avec plusieurs méthodes
   - un `let f = (x) => x + 1;`
   - une string `"Bonjour 👋 le monde"`
2. Taper rapidement 20 caractères, confirmer aucune laggy-typing.
3. F2 sur un local → la UI rename apparaît, le renaming fonctionne.
4. Placer le curseur après `:` dans `c.get(|)` → signatureHelp affiche
   `get`, pas `inc`.
5. Ctrl+Click sur le nom d'une classe → saute à la déclaration (pas à
   la première méthode).
6. Hover sur une variable après l'emoji → affiche le bon type.

Si ces 6 points passent, le LSP est prêt pour usage.

---

**Fin de l'audit.**

---

## Annexe A — Fichiers lus

Toutes les sources du crate :
- `lib.rs`, `analysis.rs`, `document.rs`, `server.rs`, `diagnostics.rs`,
  `conversions.rs`, `hover.rs`, `goto.rs`, `document_symbols.rs`,
  `completion.rs`, `signature_help.rs`, `references.rs`, `rename.rs`,
  `inlay_hints.rs`, `semantic_tokens.rs`, `code_actions.rs`,
  `workspace_symbols.rs`, `stdlib.rs`, `logging.rs`, `bin/axle-lsp.rs`
- `Cargo.toml`

Tous les tests :
- `tests/smoke.rs`, `tests/handlers.rs`, `tests/p1.rs`, `tests/p2.rs`,
  `tests/p2_extras.rs`

## Annexe B — Index des bugs par module

| Module | Bugs |
|---|---|
| `rename.rs` | L-01 (prepareRename) |
| `signature_help.rs` | L-02 (method first-only), L-04 (active_param_index) |
| `conversions.rs` | L-03 (UTF-16) |
| `server.rs` | L-05 (no debounce), L-15 (DashMap race) |
| `inlay_hints.rs` | L-06 (`find('=')` lambda), L-10 (dead code) |
| `code_actions.rs` | L-07 (string-match on error msg) |
| `workspace_symbols.rs` | L-08 (per-doc cap), L-09 (not fuzzy) |
| `goto.rs` | L-11 (type span) |
| `references.rs` | L-12 (methods/fields/types non navigables) |
| `completion.rs` | L-13 (no in-scope locals, no context) |
| `document.rs` | L-14 (docstring trompeur) |
| `semantic_tokens.rs` | L-16 (classification incomplète) |
