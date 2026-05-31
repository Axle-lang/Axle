# Axle LSP — audit, architecture cible & plan d'implémentation

> Document unique. Audit (§1) + architecture cible (§2) + algorithmes par handler (§3) + plan ordonné (§4) + invariants LSP↔sema (§5) + annexes (§6).
> Toute affirmation sur le code est sourcée `fichier:ligne`. Toute affirmation sur la doc est sourcée `.claude/...`. Une recommandation sans source = TODO de re-lecture, jamais une invention.

---

## §0 Préambule — sources lues

### Crate `axle_lsp` (intégralement)

`Cargo.toml`, `README.md`, `src/lib.rs`, `src/server.rs`, `src/document.rs`, `src/analysis.rs`, `src/conversions.rs`, `src/diagnostics.rs`, `src/hover.rs`, `src/goto.rs`, `src/completion.rs`, `src/references.rs`, `src/rename.rs`, `src/code_actions.rs`, `src/document_symbols.rs`, `src/workspace_symbols.rs`, `src/semantic_tokens.rs`, `src/inlay_hints.rs`, `src/signature_help.rs`, `src/stdlib.rs`, `src/logging.rs`, `src/bin/axle-lsp.rs`, `tests/smoke.rs`, `tests/handlers.rs`, `tests/p1.rs`, `tests/p2.rs`, `tests/p2_extras.rs`.

### Dépendances critiques

- `axle_diagnostics` : `lib.rs`, `span.rs`, `source.rs` (entier).
- `axle_hir` : `lib.rs`, `ids.rs`, `builtins.rs`, `naming.rs`, `expr/mod.rs`, `expr/payloads.rs` (signatures), `expr/call_target.rs`, `stmt/mod.rs`, `stmt/payloads.rs` (head), `program/mod.rs` (head), `program/function.rs`, `program/binding.rs`, `program/type_def.rs`, `visitor/mod.rs`, `visitor/visit.rs` (trait + walkers de tête), `stdlib_metadata.rs` (head).
- `axle_sema` : `lib.rs`, `pretty.rs`, `span_index.rs`, `error/mod.rs`, `error/code.rs`, `error/diag.rs`, `error/msg/{name,types,access,flow}.rs`, `hir_builder/mod.rs` (entry point), `hir_builder/transforms/pipeline.rs` (signature `for_lsp`).
- `axle_parser` : `lib.rs`, `error.rs`, `README.md`.
- `axle_ast` : `lib.rs`, `program.rs`, `expression/mod.rs`, `declaration/mod.rs`, `declaration/function.rs`, `declaration/class.rs`.
- `axle_common` : `lib.rs`, `abi.rs` (modules `fn_name`, `stdlib_symbol`, `symbol`, `libraries`).

### Documentation projet

`.claude/docs/README.md`, `.claude/docs/overview/{crate-layout, pipeline, philosophy}.md`, `.claude/docs/sema/README.md`, `.claude/docs/sema/pipeline/config.md`, `.claude/docs/errors/{README, catalogue}.md`, `.claude/roadmap/lsp-roadmap.md`, `.claude/roadmap/remaining.md`.

### Tests samples

Inventaire complet (`tests/samples/compile_pass` = 243 fichiers, 5 485 lignes au total, max 1,9 KB ≈ 60 lignes ; `compile_fail` = ~40 fichiers). Lecture en clair de `hello.axle`, `exit_code.axle`, `oop/`, `undefined_variable.axle`, `type_mismatch.axle`, `method_wrong_arg_type.axle`.

### Non lu (volontairement hors scope LSP)

- `axle_codegen/*` — interdit par R-06 et hors scope.
- `axle_runtime/*` — runtime FFI, sans intérêt pour le LSP.
- `axle_sema/src/hir_builder/checks/*`, `transforms/*`, `assignability/*` — internals sema. Surface publique consommée par le LSP couverte.
- 99 % des samples — taille uniforme, suffisant d'en lire 6.
- `axle_sema/src/pretty/hir_dump.rs` (corps) — `pretty_hir` signature lue, suffisant.

---

## §1 Audit

### §1.1 État couche par couche

#### Couche 1 — Transport JSON-RPC (`bin/axle-lsp.rs`, `logging.rs`)

Baseline tout-✅ (stdio framing, stdout préservé, filter `RUST_LOG`, init tracing) — couche saine, aucun travail ouvert.

#### Couche 2 — Dispatch handlers (`server.rs`)

| Aspect | État | Source |
|---|---|---|
| Trait `LanguageServer` implémenté | ✅ 13 méthodes | `server.rs:91-348` |
| `panic::catch_unwind` par handler | ✅ via helper `with_doc` | `server.rs:77-88` |
| Capabilities advertised | ✅ 11 features | `server.rs:96-134` |
| Lock contention | ❌ `with_doc` garde un `DashMap::get` (read guard) pendant TOUTE l'exécution du handler | `server.rs:77-88` |
| Pattern catch_unwind dupliqué | ❌ `workspace/symbol` et `rename` recopient le bloc | `server.rs:288-301, 337-347` |
| `text_document_sync` | ⚠️ déclaré `FULL` au lieu d'`INCREMENTAL` | `server.rs:97-99` |

Verdict : **dispatch fonctionnel, structure du locking inadaptée à >1 requête concurrente sur le même fichier**.

#### Couche 3 — Session state (`document.rs`)

| Aspect | État | Source |
|---|---|---|
| Rope-backed buffer | ✅ `ropey::Rope` | `document.rs:13` |
| `last_good_analysis` cross-edit | ⚠️ existe, **utilisé par 1 handler sur 12** (`code_actions`) | `document.rs:20-26`, `code_actions.rs:31-36` |
| Version tracking | ✅ champ `version: i32` | `document.rs:14` |
| `replace_all` clear report | ✅ comportement documenté | `document.rs:49-53` |
| Édition incrémentale via rope | ❌ rope reconstruit `from_str` à chaque change | `document.rs:50` |

Verdict : **les structures sont là, le câblage exploite 10 % de leur valeur**.

#### Couche 4 — Cache HIR (`analysis.rs`)

| Aspect | État | Source |
|---|---|---|
| `AnalysisReport` agrégé (lex+parse+sema+span_index) | ✅ | `analysis.rs:28-46` |
| `Analysis` partiel après échec sema | ❌ sema retourne `Err` → toute analyse perdue | `analysis.rs:91-96` |
| `SourceMap` co-localisé | ✅ — chaque report porte son `SourceMap` | `analysis.rs:13`, `52-54` |
| Sema appelé en mode LSP | ⚠️ via `with_inline_trivial(false)` au lieu de `for_lsp()` | `analysis.rs:80` vs `.claude/docs/sema/pipeline/config.md:31` |
| Re-pipeline complet à chaque édition | ❌ aucun caching inter-requêtes | `analysis.rs:51-98` + `server.rs:52-73` |
| Debounce | ❌ inexistant malgré la doc qui l'affirme | `.claude/roadmap/lsp-roadmap.md:14` vs `grep` négatif |

Verdict : **rétro-doc qui ment. Niveau MVP confirmé, prod : non**.

#### Couche 5 — Indexation symboles

| Aspect | État | Source |
|---|---|---|
| `SpanIndex` (offset → `HirNodeId`) | ✅ `BTreeMap<(SourceId, u32), Vec<SpanEntry>>` | `axle_sema/src/span_index.rs:35-41` |
| Index local au document | ⚠️ recréé à chaque `analyze_once` | `analysis.rs:83` |
| Index workspace | ❌ aucun | absence dans `workspace_symbols.rs` |
| Index reverse-deps cross-file | ❌ aucun (architecturalement impossible : `SourceMap` mono-fichier) | `analysis.rs:51-53` |

Verdict : **suffisant pour un fichier, inutile pour un workspace**.

### §1.2 Features LSP — présent / partiel / absent

| Feature | État | Fichier | Verdict |
|---|---|---|---|
| `initialize` + `initialized` + `shutdown` | ✅ | `server.rs:94, 143, 149` | OK |
| `textDocument/didOpen` | ✅ | `server.rs:154` | OK |
| `textDocument/didChange` | ⚠️ `FULL` sync | `server.rs:164-173` | **P1 : passer en INCREMENTAL** |
| `textDocument/didClose` | ✅ + clear diagnostics | `server.rs:176-182` | OK |
| `textDocument/publishDiagnostics` | ⚠️ `code` absent pour lex/parse, hint flatten dans message | `diagnostics.rs:35-83` | **P2** |
| `textDocument/hover` | ⚠️ type + kind via Visitor O(n), pas de doc-comments, drift sur `format_type` | `hover.rs` | **P1** |
| `textDocument/definition` | ⚠️ fonctionne sur locals/params/calls/fields/structInit ; `type_span` est un hack "premier méthode/champ" | `goto.rs:85-100` | **P1** |
| `textDocument/declaration` | ❌ absent | — | P3 |
| `textDocument/typeDefinition` | ❌ absent | — | P3 |
| `textDocument/implementation` | ❌ absent | — | P3 |
| `textDocument/references` | ⚠️ O(n) walk complet, builtins/lambdas/imports non couverts | `references.rs:74-109` | **P2** |
| `textDocument/documentHighlight` | ❌ absent | — | P2 |
| `textDocument/rename` | ⚠️ fonctionne sur locals/params/fns user ; `prepareRename` placeholder cassé | `rename.rs:98-110` | **P1 bug** |
| ~~`textDocument/completion`~~ | ~~⚠️ non contextuelle (pas de filtrage après `.`/`::`), tous les keywords renvoyés partout, pas de snippets~~ | ~~`completion.rs`~~ | ~~**P0**~~ ✅ **FINALISÉ** (contextuelle) |
| `textDocument/signatureHelp` | ⚠️ `active_param_index` faux par construction (commentaire l'admet), retombe sur le premier method id pour ctor | `signature_help.rs:115-122, 86-98` | **P1** |
| `textDocument/codeAction` | ⚠️ couvre 1 code sur 28 (E0002 seul) | `code_actions.rs:74` vs `axle_sema/src/error/code.rs:26-101` | **P1** |
| `textDocument/documentSymbol` | ✅ classes nestent leurs méthodes/champs ; `type_span` fallback | `document_symbols.rs` | OK |
| `workspace/symbol` | ⚠️ scan uniquement les fichiers `didOpen` ; pas de crawl FS | `workspace_symbols.rs:18-37` | **P2** |
| ~~`textDocument/semanticTokens/full`~~ | ~~⚠️ spans = call entier (englobe les parens + args)~~ | ~~`semantic_tokens.rs:95-99`~~ | ~~**P2**~~ ✅ **FINALISÉ** (callee_span) |
| `textDocument/semanticTokens/range` | ❌ déclaré `range: Some(false)` | `server.rs:128` | P2 |
| `textDocument/semanticTokens/delta` | ❌ pas implémenté | — | P3 |
| `textDocument/inlayHint` | ⚠️ recherche du `=` via byte slice du rope, fragile sur déclaration multi-ligne / pattern decl | `inlay_hints.rs:87-92` | **P2** |
| `textDocument/foldingRange` | ❌ absent | — | P2 |
| `textDocument/selectionRange` | ❌ absent | — | P3 |
| `textDocument/formatting` | ❌ absent (gated sur crate `axle_fmt` à créer) | `.claude/roadmap/lsp-roadmap.md:36-37` | P3 |
| `textDocument/onTypeFormatting` | ❌ absent | — | P3 |
| `textDocument/rangeFormatting` | ❌ absent | — | P3 |
| `textDocument/documentLink` | ❌ absent (pour les `use std/...` clickables) | — | P3 |
| `textDocument/codeLens` | ❌ absent | — | P3 |
| `textDocument/linkedEditingRange` | ❌ absent | — | P3 |
| `textDocument/prepareCallHierarchy` | ❌ absent | — | P3 |
| `textDocument/prepareTypeHierarchy` | ❌ absent | — | P3 |
| `workspace/didChangeWatchedFiles` | ❌ absent | — | **P1** (sans ça pas de cross-file) |
| `workspace/configuration` | ❌ absent | — | P3 |
| `workspace/executeCommand` | ❌ absent | — | P3 |
| `$/cancelRequest` | ❌ pas géré explicitement (tower-lsp gère le minimum) | — | P2 |

### §1.3 Bugs latents

**BUG-LSP-01 — `stdlib.rs:19` : `.expect()` viole la contrainte dure no-panic.**
```rust
bincode::deserialize::<StdlibMetadata>(axle_stdlib::STDLIB_METADATA)
    .expect("stdlib_meta.bin embedded in axle-lsp failed to deserialize. ...");
```
Si le bytecode embarqué est corrompu, le binaire LSP crash au premier appel à `stdlib()`. La constitution du repo (`CLAUDE.md`, `remaining.md:673-674`) interdit `panic!`/`unwrap`/`expect` hors tests. Doit retourner `Result` ou retomber sur `StdlibMetadata::default()` avec log d'erreur.

**BUG-LSP-02 — `conversions.rs:22-30` : UTF-16 cassé dans le sens LSP → byte offset.**
```rust
let raw = line_start.checked_add(pos.character as usize)?;
```
Le code traite `Position::character` comme un byte offset. La spec LSP 3.17 (sortie en UTF-16). `axle_diagnostics::source::SourceMap::span_to_lsp_range` (`source.rs:142-160`) gère correctement UTF-16 dans le sens HIR → LSP (via `column_bytes_to_utf16`). Le sens inverse n'a pas son symétrique. Tout fichier contenant un caractère non-ASCII avant le curseur → décalage de position → hover/goto/completion peuvent toucher le mauvais node. Commentaire du code l'admet (`conversions.rs:9-14`). Affecte chaque commentaire français, chaque string littérale UTF-8.

**BUG-LSP-03 — `rename.rs:98-110` : `identifier_at_node` retourne toujours `None`.**
```rust
fn identifier_at_node(_hir: &HirProgram, _node: HirNodeId, _rope: &ropey::Rope)
    -> Option<(axle_diagnostics::Span, String)> {
    None  // ← stub permanent
}
```
Appelée uniquement depuis `rename::prepare` (`rename.rs:32`) via le `?` qui propage `None`. Conséquence : **`prepareRename` retourne toujours `None`** → les éditeurs (VSCode, Helix) tombent dans le chemin de fallback où ils tentent un rename sans validation préalable, ou affichent "rename not available". Mais le test `prepare_rename_none_on_nothing_under_cursor` (`tests/p1.rs:153-158`) **passe** uniquement parce qu'on teste sur whitespace, jamais sur un vrai identifier. Bug latent caché par tests trop permissifs.

**BUG-LSP-04 — `signature_help.rs:115-122` : `active_param_index` faux par construction.**
```rust
fn active_param_index(call: &HirCallExpr, _cursor: u32) -> u32 {
    call.args.len().saturating_sub(1) as u32
}
```
Renvoie `args.len() - 1` quoi qu'il arrive (`_cursor` non utilisé). Pour `f(a|, b)` (curseur sur premier param), retourne `1` (le b). Pour `f(|)`, retourne `0` (ok par hasard). Le commentaire l'admet (`signature_help.rs:119-122`). Correct fix : compter les virgules dans le rope entre le `(` ouvrant et l'offset du curseur.

**BUG-LSP-05 — `goto.rs:85-100` : `type_span` retombe sur "premier méthode/champ".**
```rust
fn type_span(id: TypeId, hir: &HirProgram) -> Option<Span> {
    let (_, def) = hir.types.get(id.0 as usize)?;
    match def {
        HirTypeDef::Class { methods, .. } => methods.first()
            .and_then(|&mid| hir.functions.get(mid.0 as usize).map(|f| f.span)),
        HirTypeDef::Struct { fields, .. } => fields.first().map(|f| f.span),
        ...
    }
}
```
Cause architecturale : `HirTypeDef` ne porte pas de span propre (`axle_hir/src/program/type_def.rs:21-83`). Goto-def sur `MyClass` saute sur le span du premier champ/méthode, ce qui peut faire **scroller à plusieurs lignes en dessous** du `class MyClass {`. Sur une classe sans méthode ni champ (interfaces vides) : `None`. Le même hack est dupliqué dans `workspace_symbols::first_span` (`workspace_symbols.rs:108-125`) et `document_symbols::class_span` (`document_symbols.rs:154-165`). **Fix sema-side : ajouter `span: Span` à `HirTypeDef::{Struct, Class, Interface, Enum, Alias}`** ; lowering existe déjà via `ClassDecl` AST.

> Note : l'enabler sema existe désormais (`HirTypeDef::span` / `HirProgram::type_def_span`). Le rewiring côté LSP (`goto::type_span`, `workspace_symbols::first_span`, `document_symbols::class_span`) reste à faire.

**BUG-LSP-06 — `code_actions.rs:83-94` : parsing du message au regex-light pour récupérer le nom de la variable indéfinie.**
```rust
fn parse_undefined_name(message: &str) -> Option<String> {
    message.split_once("Undefined variable:").map(|(_, n)| {
        n.trim().trim_end_matches('\'').trim_start_matches('\'').to_string()
    })...
}
```
Couplage textuel direct à la format string `SemanticError::undefined_variable` (`axle_sema/src/error/msg/name.rs:9`). Toute modification du message côté sema → silently breaks code actions LSP. **Fix : sema doit exposer un `SemanticError::data: HashMap<&'static str, String>` structuré** (à minima `data: { "missing": "foo" }` pour E0002), exporté en `Diagnostic.data` LSP. Ou : ajouter un champ typé `affected_name: Option<String>` à `SemanticError`.

**BUG-LSP-07 — `document.rs:49-53` : `replace_all` clear `report` immédiatement.**
```rust
pub fn replace_all(&mut self, text: &str, version: i32) {
    self.rope = Rope::from_str(text);
    self.version = version;
    self.report = None;  // ← report wiped, last_good_analysis preserved
}
```
Pendant la fenêtre entre l'édition et la fin de `reanalyze`, **tout handler qui lit `report` retourne `None`** (`hover`, `goto`, `references`, `rename`, `signature_help`, `inlay_hints`, `semantic_tokens`, `document_symbols`). Seul `code_actions` consulte `last_good_analysis`. UX : pendant que l'utilisateur tape, hover disparaît. Le commentaire (`document.rs:42-48`) reconnaît la limitation. **Fix : tous les read-only handlers doivent fallback sur `last_good_analysis` quand `report` n'a pas encore re-pipelined**.

**BUG-LSP-08 — `inlay_hints.rs:39-46` : `position_to_byte_offset` UTF-16 ignoré + `u32::try_from(...).unwrap_or(u32::MAX)`.**
Même UTF-16 bug que BUG-LSP-02, en plus du `unwrap_or(u32::MAX)` qui transforme silencieusement un overflow en un sentinel. Sur fichier > 4 GiB (jamais en pratique, mais le code admet la possibilité), la fenêtre visible devient nulle.

**BUG-LSP-09 — `inlay_hints.rs:79-96` : recherche du `=` via `rope_slice + .find('=')`.**
```rust
let snippet = rope_slice(rope, stmt_span.start(), stmt_span.end())?;
let eq_off = snippet.find('=')?;
```
Faux dès qu'on a `let x : MyMap<K = V> = init;` (le `=` dans les bounds générique apparaît avant l'init), ou pattern decl `let (a, b) = ...`, ou `let x: i32 =\n init;` (multi-ligne). Sur la grammaire actuelle qui ne supporte pas les bounds-with-default, c'est passable, mais l'hypothèse est non documentée.

**BUG-LSP-10 — `server.rs:82-87` : panique du handler swallowed → fallback retourné silencieusement.**
```rust
match std::panic::catch_unwind(AssertUnwindSafe(|| f(&doc))) {
    Ok(v) => v,
    Err(panic) => { tracing::error!(?uri, ?panic, "handler panicked"); fallback }
}
```
Le log va sur stderr (correct), mais le client ne reçoit aucun signal. **Aucun handler n'utilise `client.show_message(...)` pour informer l'utilisateur qu'une requête a paniqué.** Bug d'UX silencieux.

**BUG-LSP-12 — Roadmap qui ment.**
`.claude/roadmap/lsp-roadmap.md:14` affirme : « The debounce (150 ms) in `analysis.rs` handles most per-keystroke latency ». `grep -rn "debounce\|150" crates/axle_lsp/src` → vide. Doc à corriger **ou** code à ajouter.

**BUG-LSP-13 — `PipelineConfig::for_lsp()` jamais appelée par le LSP.**
- `axle_sema/src/hir_builder/transforms/pipeline.rs:126` définit le preset.
- `.claude/docs/sema/pipeline/config.md:31, 37` documente que le LSP doit l'utiliser.
- `axle_lsp/src/analysis.rs:80` n'utilise que `with_inline_trivial(false)`.

Effet par accident : `hir_builder/mod.rs:222-226` désactive dce/peephole/strength_reduce **si** `inline_trivial == false`. Le résultat final est équivalent, mais l'API contractuelle est morte côté LSP. Drift à corriger : soit appeler `for_lsp()` explicitement, soit retirer le preset.

> Note : le preset sema `for_lsp()` existe et est stabilisé ; le câblage côté LSP (`analysis.rs::analyze_once`) reste à faire.

### §1.4 Violations de responsabilité

**VIOL-LSP-01 — Re-implémentation de `pretty_type` dans `hover.rs`, surface divergente.**

`axle_sema::pretty::pretty_type(types, ty)` (`crates/axle_sema/src/pretty.rs:21-72`) est la SSOT pour rendre un `HirType` en string user-facing. Le LSP réimplémente la fonction dans `hover.rs:72-112` comme `format_type`. Pire, **les deux divergent** :

| Type | sema `pretty_type` | LSP `format_type` |
|---|---|---|
| `HeapOwned(i32)` | `i32*` (C-style) | `own<i32>` (Axle-source-style) |
| `HeapShared(i32)` | `shared<i32>` | `shared<i32>` (concordant) |
| `Borrow(i32)` | `&i32` | `&i32` (concordant) |
| `Array { elem: i32, .. }` | `Array<i32>` | `[i32; N]` ou `[i32]` (selon size) |
| `Nullable(Unit)` | `null` | `void?` (drift) |

Un message d'erreur dans VSCode dira « expected `Point*`, got `null` » pendant qu'un hover dira « `own<Point>` ». Deux dialectes pour le même langage. **Fix : `hover.rs` doit appeler `axle_sema::pretty::pretty_type(&analysis.hir.types, ty)`**. La fonction est `pub`, l'import est gratuit (sema est déjà en deps), R-06 respecté.

**VIOL-LSP-02 — Constantes hardcodées au lieu de `axle_hir::naming::*`.**

Le hook "skip synthetic ctor/dtor" est implémenté **par chaîne hardcodée `"::__"`** dans **5 fichiers du LSP** :

- `completion.rs:118` : `if f.name.contains("::__")`
- `code_actions.rs:104` : `if f.name.contains("::__")`
- `workspace_symbols.rs:51` : `if f.name.contains("::__")`
- `rename.rs:132` : `if f.name.contains("::__")`
- `hover.rs:198` : `Function(id) => ... f.name` (pas de filtre mais expose le `::__`)

`axle_hir/src/naming.rs:16-23` définit pourtant :
```rust
pub const CTOR_SUFFIX: &str = "::__ctor";
pub const DTOR_SUFFIX: &str = "::__dtor";
pub fn is_internal(name: &str) -> bool { name.starts_with(INTERNAL_PREFIX) }
```

Violation directe de R-03/R-04 « single source for shared types » (`.claude/docs/overview/crate-layout.md:42-46`) sur le périmètre du LSP. **Fix : un helper `crate::naming::is_synthetic_user_function(f) -> bool` qui consomme `CTOR_SUFFIX`/`DTOR_SUFFIX` de `axle_hir::naming`**.

> Note : la SSOT sema (`axle_hir::naming::{CTOR_SUFFIX, DTOR_SUFFIX, is_internal}`) existe ; le rewiring des 5 sites LSP reste à faire.

**VIOL-LSP-03 — Code actions parse du texte du message au lieu de consommer de la donnée structurée.**

Cf. BUG-LSP-06. Le LSP ré-extrait l'information à partir de la string générée par sema. C'est la définition même d'un drift en attente. **Fix sema-side : `SemanticError` doit porter une charge structurée (`affected_name: Option<String>`, `expected: Option<String>`, `found: Option<String>`)**, exposée en `Diagnostic.data` côté LSP.

**VIOL-LSP-04 — `signature_help::resolve_callee` fait de la résolution de méthode.**

`signature_help.rs:99-110` :
```rust
HirCallTarget::Method { class, method } => {
    let (_, def) = hir.types.get(class.0 as usize)?;
    let methods = match def {
        axle_hir::HirTypeDef::Class { methods, .. } => methods,
        _ => return None,
    };
    let fid = methods.get(method.0 as usize).copied()?;
    hir.functions.get(fid.0 as usize)
}
```
La logique « `MethodId.0` indexe directement `HirTypeDef::Class.methods` » est un invariant de tripwire (`.claude/roadmap/remaining.md:660-661`). Le LSP la respecte aujourd'hui ; si sema décide demain de changer la convention (par exemple en passant à une table indirecte pour les overrides virtuels), **5 fichiers LSP cassent silencieusement**. **Fix : sema doit exposer `HirProgram::resolve_method(class: TypeId, method: MethodId) -> Option<&HirFunction>`**, consommée par signature_help + goto + hover.

> Note : `HirProgram::resolve_method` existe désormais côté sema/HIR ; le câblage côté LSP (signature_help + goto + hover) reste à faire.

**VIOL-LSP-05 — Re-implémentation de la détection de spans synthétiques.**

`document_symbols.rs:174, 211`, `workspace_symbols.rs:48`, `rename.rs:137` utilisent tous `f.span.source().is_anonymous()` comme proxy pour « ce node n'a pas de provenance source ». C'est correct, mais éclaté à 4 endroits. Aurait dû être un helper sur `axle_diagnostics::Span` : `Span::is_user_visible() -> bool` (= `!source().is_anonymous() && !is_synthetic()`).

### §1.5 Doublons (helpers à factoriser)

| Code dupliqué | Fichiers | Helper proposé |
|---|---|---|
| `find_expr_with_fn` (visiteur "smallest matching HirNodeId + enclosing fn") | `hover.rs:44-69`, `goto.rs:112-155`, `references.rs:58-109`, `signature_help.rs:39-81` | `crate::providers::resolve::expr_at_cursor(doc, pos) -> Option<ResolvedCursor>` |
| `to_tower_range(report.source_map.span_to_lsp_range(span)?)` | 8 sites | `crate::providers::resolve::span_to_range(report, span) -> Option<Range>` |
| `position_to_offset + span_index.smallest_enclosing` | `hover.rs:21-25`, `goto.rs:22-25`, `references.rs:38-41`, `rename.rs:27-30`, `signature_help.rs:26-27` | Idem `expr_at_cursor` |
| `f.name.contains("::__")` | 4 sites (cf. VIOL-LSP-02) | `crate::naming::is_synthetic_user_function(f)` |
| `f.span.source().is_anonymous()` filter | 4 sites | `crate::naming::is_user_visible(span)` |
| `with_doc + catch_unwind` | `server.rs:77-88` + un duplicate dans `symbol` et `rename` | helper unique `fn dispatch_doc<R>(...)` |
| `format_type` (`HirType` rendering) | `hover.rs:72-124`, `completion.rs:154-196`, `document_symbols.rs:190-202`, `signature_help.rs:124-148` | **Utiliser `axle_sema::pretty::pretty_type`** (déjà existant) |
| `levenshtein` | `code_actions.rs:161-183` | Si réutilisé, déplacer dans `crate::providers::fuzzy::levenshtein` (mais une seule call site aujourd'hui) |

### §1.6 Naming / sémantique

- `Document.report: Option<AnalysisReport>` + `Document.last_good_analysis: Option<Analysis>` — deux noms confus. Plus parlant : `current: Option<AnalysisReport>` + `last_clean: Option<Analysis>`.
- `analyze_once` — verbeux mais OK, exprime bien la non-incrémentalité.
- `ExprFinder` (`hover.rs:53`), `Finder` (`goto.rs:130`), `CursorClassifier` (`references.rs:68`), `CallFinder` (`signature_help.rs:53`) — quatre noms pour la même mécanique de visitor "stoppe quand tu trouves l'id". Devrait être un seul `HirNodeLocator`.
- `Collector` apparaît 3 fois (`semantic_tokens.rs:77`, `references.rs:146`, `inlay_hints.rs:48`) — chacun fait un truc différent. Renommer en ~~`TokenCollector`~~ (✅ fait), `ReferenceCollector`, `InlayHintCollector`.
- `references::RefTarget` — bon nom, mais l'enum n'a aucune variante `Field` ni `Method`. Devrait s'appeler `NavigableSymbol` ou `RenameableSymbol` parce qu'il sert aussi à rename.

### §1.7 Synthèse priorisée

#### P0 (bloquant pour annoncer le LSP en prod)

1. **UTF-16 dans `conversions.rs`** — corrompt toutes les positions sur fichiers non-ASCII (BUG-LSP-02, BUG-LSP-08).
2. **`prepareRename` cassé** — stub permanent (BUG-LSP-03).
3. **`.expect()` dans `stdlib.rs`** — viole la contrainte hard no-panic (BUG-LSP-01).
4. ~~**Completion non contextuelle** — keywords + tout le stdlib renvoyés peu importe le contexte ; pas de filtrage après `.` ni `::`, pas de snippets. Inutilisable en pratique sur un projet réel.~~ ✅ **FINALISÉ** — completion désormais contextuelle.
5. **Pendant l'édition, hover/goto/etc disparaissent** — `replace_all` wipe `report`, handlers fallback non câblé (BUG-LSP-07).
6. **Lock contention** — `with_doc` garde le `DashMap::get` pendant tout le handler ; 2 requêtes parallèles sur le même fichier se sérialisent.

#### P1 (bloquant pour la qualité prod)

7. **`signature_help` `active_param_index`** faux par construction (BUG-LSP-04).
8. **`goto::type_span`** — saute au mauvais endroit (BUG-LSP-05). Fix : ajouter `span: Span` à `HirTypeDef`.
9. **Re-implémentation de `format_type`, drift sur `HeapOwned`/`Nullable`/`Array`** (VIOL-LSP-01).
10. **Constantes hardcodées `"::__"`** en 4 endroits (VIOL-LSP-02).
11. **Code actions couvrent 1/28 codes E** — au minimum E0014, E0015, E0016, E0017, "use std/x::Y" (E0002 stdlib_type_needs_use) devraient avoir un quick-fix.
12. ~~**Tokens sémantiques colorent le call entier** (BUG-LSP-11). Fix sema-side : `HirCallExpr.callee_span`.~~ ✅ **FINALISÉ** — `HirCallExpr.callee_span`/`name_span` câblé.
13. **`text_document_sync` FULL au lieu d'INCREMENTAL** — perte de perf sur chaque keystroke d'un gros fichier.
14. **`code_actions::parse_undefined_name`** parse du texte (BUG-LSP-06, VIOL-LSP-03).
15. **Debounce inexistant** (BUG-LSP-12). À ajouter, 150 ms par défaut (cohérent avec la doc).
16. **`workspace/didChangeWatchedFiles`** absent — pas de réaction aux fichiers modifiés hors éditeur.

#### P2 (qualité)

17. **`workspace/symbol`** crawl FS absent — limite l'usage du Cmd+T.
18. **`textDocument/documentHighlight`** absent.
19. **`textDocument/foldingRange`** absent.
20. **References : O(n) walk par requête** — devrait être indexé.
21. **`SemanticError::hint`** flatten dans message au lieu de `Diagnostic.related_information`.
22. **Parse/lex errors n'ont pas de `code`** — pas de catalogue catégorisé pour eux.
23. **Helpers dupliqués** (cf. §1.5).
24. **Hover ne lit pas les doc-comments** alors que `axle_lexer` les conserve (`.claude/docs/overview/pipeline.md:34`).
25. **Hover ne montre pas le contenu d'une `StringLiteral`** (alors que `hir.strings[id]` est dispo).
26. **`HirCallTarget::Lambda(_)` et `Import(_)`** ignorés par les handlers — silencieux le jour où lambdas landent.

#### P3 (extensions futures)

27. **`textDocument/declaration`**, **`typeDefinition`**, **`implementation`**.
28. **`prepareCallHierarchy` + `prepareTypeHierarchy`**.
29. **Refactor code actions** : extract function, inline, change-signature.
30. **`semanticTokens/delta`**.
31. **`textDocument/formatting`** (gated sur `axle_fmt` à créer — cf. roadmap).
32. **`documentLink`** pour les `use std/...`.
33. **`codeLens`** pour "N references" au-dessus des fns.
34. **`linkedEditingRange`** pour rename live des occurrences.

---

## §2 Architecture cible

### §2.1 Arborescence proposée

```
crates/axle_lsp/
├── Cargo.toml
├── README.md
└── src/
    ├── lib.rs                          # pub use server::AxleLanguageServer
    ├── bin/
    │   └── axle-lsp.rs                 # stdio entry point (inchangé)
    │
    ├── server/                         # transport / dispatch
    │   ├── mod.rs                      # struct AxleLanguageServer + LanguageServer impl
    │   ├── capabilities.rs             # tous les `ServerCapabilities { ... }` ici
    │   ├── dispatch.rs                 # helper `fn dispatch_doc<R>(...)` (catch_unwind unifié)
    │   └── lifecycle.rs                # did_open / did_change / did_close / initialize
    │
    ├── session/                        # état partagé inter-handlers
    │   ├── mod.rs                      # struct Session + SessionMap
    │   ├── document.rs                 # struct Document (rope + version)
    │   ├── workspace.rs                # WorkspaceIndex (cross-file)
    │   └── debounce.rs                 # token de debounce 150ms par URI
    │
    ├── cache/                          # cache HIR + invalidation
    │   ├── mod.rs                      # struct HirCache
    │   ├── analysis.rs                 # AnalysisReport + analyze_once (déplacée)
    │   ├── eviction.rs                 # LRU ou size-based pour gros workspaces
    │   └── partial.rs                  # AnalysisProjection (HIR partiel sur parse-fail)
    │
    ├── indexing/                       # index globaux
    │   ├── mod.rs
    │   ├── span_index.rs               # wrapper autour de axle_sema::span_index
    │   ├── symbol_index.rs             # name → (Vec<Location>) pour workspace/symbol
    │   ├── reference_index.rs          # FunctionId/LocalId/ParamId → Vec<Span>
    │   └── workspace_crawl.rs          # walkdir initial + watcher fs
    │
    ├── conversion/                     # Position/Range/Span ↔ LSP wire
    │   ├── mod.rs
    │   ├── position.rs                 # utf16↔byte (LE SEUL endroit où on touche le rope pour conversion)
    │   ├── range.rs                    # Span → Range
    │   └── markup.rs                   # builders for MarkdownContent
    │
    ├── naming/                         # helpers de nommage HIR (proxies vers axle_hir::naming)
    │   ├── mod.rs
    │   └── helpers.rs                  # is_synthetic_user_function, is_user_visible, ...
    │
    ├── providers/                      # logique réutilisable par les handlers
    │   ├── mod.rs
    │   ├── resolve.rs                  # expr_at_cursor, classify_cursor
    │   ├── render.rs                   # signatures fn/method/struct rendues (via sema::pretty)
    │   ├── doc_comments.rs             # extraction des `/// ...` depuis le rope
    │   ├── completion_context.rs       # détection: après '.', '::', dans imports, ...
    │   ├── fuzzy.rs                    # Levenshtein (utilisé par code_actions + completion)
    │   └── stdlib.rs                   # OnceLock<StdlibMetadata>
    │
    ├── handlers/                       # un fichier par méthode LSP (< 350 LoC)
    │   ├── mod.rs
    │   ├── navigation/
    │   │   ├── mod.rs
    │   │   ├── goto_definition.rs
    │   │   ├── goto_declaration.rs
    │   │   ├── goto_type_definition.rs
    │   │   ├── goto_implementation.rs
    │   │   ├── references.rs
    │   │   ├── document_highlight.rs
    │   │   └── call_hierarchy.rs
    │   ├── completion/
    │   │   ├── mod.rs
    │   │   ├── keyword.rs
    │   │   ├── identifier.rs           # locals/params/fns user
    │   │   ├── member.rs               # après '.'
    │   │   ├── scoped.rs               # après '::'
    │   │   ├── stdlib.rs               # stdlib exports
    │   │   ├── snippets.rs
    │   │   └── ranking.rs
    │   ├── diagnostics/
    │   │   ├── mod.rs
    │   │   └── publish.rs              # SemanticError → Diagnostic (l'unique pont)
    │   ├── refactor/
    │   │   ├── mod.rs
    │   │   ├── rename.rs
    │   │   ├── prepare_rename.rs
    │   │   └── code_actions/
    │   │       ├── mod.rs
    │   │       ├── e0002_undefined.rs
    │   │       ├── e0014_undefined_type.rs
    │   │       ├── e0015_method.rs
    │   │       ├── e0016_field.rs
    │   │       ├── e0017_namespace.rs
    │   │       ├── stdlib_use.rs       # auto-import use std/...
    │   │       └── stringify_concat.rs # E0001 string_concat_non_string
    │   ├── info/
    │   │   ├── mod.rs
    │   │   ├── hover.rs
    │   │   ├── signature_help.rs
    │   │   ├── inlay_hints.rs
    │   │   ├── document_symbols.rs
    │   │   ├── workspace_symbols.rs
    │   │   └── folding_range.rs
    │   └── highlight/
    │       ├── mod.rs
    │       └── semantic_tokens.rs
    │
    ├── logging.rs                      # inchangé
    └── constants.rs                    # toutes les strings centralisées (cf. §6.2)

tests/
├── smoke.rs
├── handlers_navigation.rs
├── handlers_completion.rs
├── handlers_info.rs
├── handlers_refactor.rs
├── handlers_diagnostics.rs
├── concurrency.rs                      # tests de contention DashMap, debounce, cancel
├── pathological.rs                     # fichier 5kLOC, edit pendant requête, parse-fail
└── utf16.rs                            # caractères multi-bytes
```

Aucun fichier `god mod.rs` ; les `mod.rs` ne font que re-exporter.

### §2.2 Flux d'une requête (ASCII)

```
              ┌─────────────────────────────────────────────────────────┐
              │                  Editor (VSCode, Helix, ...)           │
              └───────────────┬─────────────────────────────────────────┘
                              │ JSON-RPC over stdio
              ┌───────────────▼─────────────────────────────────────────┐
              │            tower-lsp Server (bin/axle-lsp.rs)           │
              │  - frames LSP messages (Content-Length headers)         │
              │  - tokio runtime, multi-task                            │
              └───────────────┬─────────────────────────────────────────┘
                              │ async fn handler(&self, params)
              ┌───────────────▼─────────────────────────────────────────┐
              │   AxleLanguageServer (server/mod.rs)                    │
              │  - dispatch_doc(uri, fallback, work)                    │
              │    ├─ Session::get(uri) → read guard (released early)   │
              │    ├─ catch_unwind autour de work                       │
              │    └─ retour fallback + log + client.show_message       │
              └───────────────┬─────────────────────────────────────────┘
                              │ (uri, position?, params)
              ┌───────────────▼─────────────────────────────────────────┐
              │             Session (session/mod.rs)                    │
              │  - DashMap<Url, Arc<DocumentState>>                     │
              │  - WorkspaceIndex (cross-file symbols)                  │
              │  - DebounceTokens                                       │
              └───────────────┬─────────────────────────────────────────┘
                              │ Arc<DocumentState> (cheap clone)
              ┌───────────────▼─────────────────────────────────────────┐
              │           DocumentState (session/document.rs)           │
              │  - Rope (rope-backed text, ropey)                       │
              │  - version                                              │
              │  - RwLock<AnalysisSlot>                                 │
              │      ├─ current: Option<Arc<AnalysisReport>>            │
              │      └─ last_clean: Option<Arc<Analysis>>               │
              └───────────────┬─────────────────────────────────────────┘
                              │ Arc<AnalysisReport>
              ┌───────────────▼─────────────────────────────────────────┐
              │           Provider layer (providers/*)                  │
              │  - resolve::expr_at_cursor(report, pos)                 │
              │  - render::signature(callee, hir)                       │
              │  - completion_context::detect(rope, pos)                │
              │  - doc_comments::for_function(rope, fn_span)            │
              └───────────────┬─────────────────────────────────────────┘
                              │ reads only
              ┌───────────────▼─────────────────────────────────────────┐
              │   axle_sema / axle_hir / axle_diagnostics (read-only)   │
              │  - SpanIndex::smallest_enclosing                        │
              │  - pretty_type / pretty_type_id                         │
              │  - HirVisit walkers                                     │
              └───────────────┬─────────────────────────────────────────┘
                              │ HIR data
              ┌───────────────▼─────────────────────────────────────────┐
              │      Handler-specific response builder                  │
              │      (handlers/<category>/<feature>.rs)                 │
              └───────────────┬─────────────────────────────────────────┘
                              │ Result<LSP response, jsonrpc::Error>
                              ▼
                          back to client
```

### §2.3 Cycle de vie d'un document

```
                              didOpen(uri, text, version)
                                          │
                                          ▼
                          ┌─────────────────────────────────┐
                          │ Session::insert(uri, Document)  │
                          │  - rope = Rope::from_str(text)  │
                          │  - current = None               │
                          │  - last_clean = None            │
                          └────────────────┬────────────────┘
                                           │ spawn task
                                           ▼
                          ┌─────────────────────────────────┐
                          │  analyze_once(rope) — first run │
                          │  → AnalysisReport                │
                          │   ├─ if clean: last_clean = ...  │
                          │   └─ current = Some(report)      │
                          └────────────────┬────────────────┘
                                           │
                                           ▼
                                publish_diagnostics(uri, ...)


                              didChange(uri, edits, version)
                                          │
                                          ▼
                          ┌─────────────────────────────────┐
                          │ apply edits to rope (incremental)│
                          │  - no clearing of current/clean  │
                          └────────────────┬────────────────┘
                                           │
                                           ▼
                          ┌─────────────────────────────────┐
                          │ Debouncer::request_reanalyze    │
                          │  - cancel pending task for uri  │
                          │  - sleep 150ms                  │
                          │  - if no further edit, fire     │
                          └────────────────┬────────────────┘
                                           │
                                           ▼
                          ┌─────────────────────────────────┐
                          │  analyze_once(rope_snapshot)    │
                          │   ├─ if version_changed: abort  │
                          │   ├─ swap current atomically    │
                          │   └─ if clean: update last_clean│
                          └────────────────┬────────────────┘
                                           │
                                           ▼
                                publish_diagnostics(uri, ...)

                               ─ idle ─ ─ ─ ─ ─ ─ ─ ─
                                          │
                                          │  handler request
                                          ▼
                          ┌─────────────────────────────────┐
                          │  read snapshot of current OR    │
                          │  fallback on last_clean         │
                          │  (whichever is freshest with    │
                          │   a non-erroring HIR)           │
                          └─────────────────────────────────┘


                              didClose(uri)
                                          │
                                          ▼
                          ┌─────────────────────────────────┐
                          │ Session::remove(uri)            │
                          │  - cancel pending reanalyze     │
                          │  - publish_diagnostics(uri, []) │
                          └─────────────────────────────────┘
```

### §2.4 Concurrence

```
                ┌─────────────────────────────────────────────────┐
                │  tokio runtime (multi-thread, work-stealing)    │
                │                                                 │
                │  ┌──────────────────────────────────────────┐   │
                │  │  Handler tasks (1 per request)           │   │
                │  │  - read-only access to DocumentState     │   │
                │  │  - hold Arc<AnalysisReport>, no lock     │   │
                │  └────────────────┬─────────────────────────┘   │
                │                   │                             │
                │                   │ shared (immutable)          │
                │                   ▼                             │
                │  ┌──────────────────────────────────────────┐   │
                │  │  Arc<AnalysisReport>                     │   │
                │  │  (clone is refcount bump, no lock)       │   │
                │  └──────────────────────────────────────────┘   │
                │                   ▲                             │
                │                   │ swap on completion          │
                │                   │                             │
                │  ┌────────────────┴─────────────────────────┐   │
                │  │  RwLock<AnalysisSlot> per document       │   │
                │  │  - readers: handlers (microsecond reads) │   │
                │  │  - writers: reanalyze task (one at a time│   │
                │  │    per URI, debounced)                   │   │
                │  └──────────────────────────────────────────┘   │
                │                                                 │
                │  ┌──────────────────────────────────────────┐   │
                │  │  DashMap<Url, Arc<DocumentState>>        │   │
                │  │  - sharded internally                    │   │
                │  │  - get() returns Arc, no held guard      │   │
                │  └──────────────────────────────────────────┘   │
                │                                                 │
                │  ┌──────────────────────────────────────────┐   │
                │  │  DashMap<Url, JoinHandle>                │   │
                │  │  - pending reanalyze tasks               │   │
                │  │  - cancel + replace on subsequent edits  │   │
                │  └──────────────────────────────────────────┘   │
                │                                                 │
                │  ┌──────────────────────────────────────────┐   │
                │  │  Workspace index — RwLock<SymbolIndex>   │   │
                │  │  - global, swapped atomically on rebuild │   │
                │  └──────────────────────────────────────────┘   │
                └─────────────────────────────────────────────────┘
```

**Règle dure** : **`DashMap::get()` n'est jamais tenu pendant l'exécution d'un handler**. On clone `Arc<DocumentState>` immédiatement et on relâche le shard guard. Toutes les structures lourdes (rope, AnalysisReport) sont derrière `Arc` pour clone bon marché.

---

## §3 Plan algorithmique par handler

Convention :
- **R** = Responsabilité
- **Pre** = Précondition
- **Post** = Postcondition / contrat de sortie
- **Path** = cas pathologiques couverts

### §3.1 `initialize`

- **R** : annoncer les capabilities, version, serverInfo.
- **Pre** : aucune.
- **Post** : `InitializeResult` constant — toutes les strings dans `constants::capabilities::*`.
- **Arbre** : `initialize → server::capabilities::all()`.
- **Path** : `params.client_info` non utilisé aujourd'hui — à explorer pour différencier VSCode/Helix/Zed (différentes assomptions sur position encoding par exemple).

### §3.2 `did_open`

- **R** : insérer le document, lancer la première analyse, push diagnostics.
- **Pre** : URI absent ou présent (réinsertion idempotente).
- **Post** : `Document` présent ; diagnostics publiés.
- **Arbre** :
```
did_open
 ├── Session::insert(uri, Document::new(text, version))
 ├── spawn_analyze(uri, immediate=true)
 │    ├── analyze_once(rope_snapshot, uri.path())
 │    ├── Document::swap_current(report)
 │    └── client.publish_diagnostics(uri, diagnostics, version)
 └── return ()
```
- **Path** : édition arrive avant que `analyze_once` ne complète — la version check rejette le swap stale.

### §3.3 `did_change`

- **R** : appliquer les edits incrémentalement au rope, demander un re-analyze debounced.
- **Pre** : document présent (sinon LSP spec violation — on log et ignore).
- **Post** : rope mis à jour ; reanalyze task en attente.
- **Arbre** :
```
did_change(uri, changes, version)
 ├── doc = Session::get(uri)?
 ├── for each change: doc.rope.apply_edit(change) [INCREMENTAL]
 ├── doc.version = version
 ├── Debouncer::request(uri, 150ms)
 │    ├── cancel previous task if any
 │    ├── sleep
 │    └── spawn_analyze(uri, immediate=false)
 └── return ()
```
- **Path** : 100 edits dans la fenêtre 150ms — un seul re-analyze final. Edit pendant un re-analyze en cours — version check à la fin du re-analyze ; si version mismatch, drop le résultat et relance.

### §3.4 `did_close`

- **R** : retirer le document, annuler les tâches pendantes, clear les diagnostics côté client.
- **Path** : did_close arrive pendant un re-analyze → annuler la JoinHandle.

### §3.5 `textDocument/hover`

- **R** : retourner type + kind + doc-comments pour le node sous le curseur.
- **Pre** : position dans le document.
- **Post** : `Hover { contents, range }` ou `None`.
- **Arbre** :
```
hover(uri, pos)
 ├── doc = Session::get(uri)?
 ├── report = doc.snapshot_for_read()  -- current OR last_clean
 ├── analysis = report.analysis.as_ref()?
 ├── offset = conversion::position::to_byte_offset(rope, pos)?  -- UTF-16 aware
 ├── node = analysis.span_index.smallest_enclosing(report.source_id, offset)?
 ├── expr = providers::resolve::find_expr(analysis.hir, node)?
 ├── ty_md = sema::pretty::pretty_type(&hir.types, &expr.ty)
 ├── kind_md = providers::render::describe_kind(&expr.kind, &hir)
 ├── doc_md = providers::doc_comments::for_node(rope, &expr.span)
 └── return Hover { Markdown { ty_md + kind_md + doc_md }, range: span→range(expr.span) }
```
- **Path** :
  - Curseur hors texte → `None`.
  - Curseur sur whitespace → `None`.
  - Fichier en cours de re-parse → fallback sur `last_clean` mais avec range ajustée (offsets périmés). **Si offsets ne matchent plus, on s'abstient**.
  - `expr.kind == Error` → renvoyer "compile error here" en hover.
  - String literal → afficher le contenu via `hir.strings[id]`.

### §3.6 `textDocument/definition`

- **R** : naviguer vers la déclaration de l'identifier sous le curseur.
- **Arbre** :
```
definition(uri, pos)
 ├── (mêmes 5 premières étapes que hover)
 ├── match expr.kind:
 │    ├── Local(id)    → enclosing.locals[id].span
 │    ├── Param(id)    → enclosing.params[id].span
 │    ├── Global(id)   → hir.globals[id].span
 │    ├── Call(c)      → providers::resolve::callable_span(c.target, hir)
 │    │                  ├── Function(fid) → hir.functions[fid].span
 │    │                  ├── Method{...}   → hir.resolve_method(...).span
 │    │                  ├── Constructor(tid) → hir.types[tid].span  -- NEW field
 │    │                  ├── Lambda(lid)   → hir.lambdas[lid].span
 │    │                  └── Builtin/Import → None
 │    ├── Field(f)     → hir.types[f.origin].fields[f.index].span
 │    ├── StructInit(s)→ hir.types[s.ty].span                        -- NEW field
 │    ├── ScopedPath{ns,_}→ hir.types[ns].span                       -- NEW field
 │    ├── Cast(c)      → type_head_span(&c.to, hir)
 │    └── _            → None
 ├── range = span→range(target_span)
 └── return Location { uri, range }
```
- **Path** : node enclosing absent (synth ou anonyme) → `None`. Fichier en error state → fallback `last_clean` (positions périmées, retourne `None` pour rester safe).

### §3.7 `textDocument/references`

- **R** : trouver toutes les utilisations du symbole sous le curseur.
- **Arbre** :
```
references(uri, pos, include_decl)
 ├── (mêmes 5 premières étapes)
 ├── target = classify_cursor(hir, node)?
 ├── spans = ReferenceIndex::lookup(target, include_decl)  -- O(1) + O(uses)
 │             -- fallback: walk_hir_program si index pas chaud (P2)
 └── locations = spans.map(span→Location)
```
- **Path** :
  - Builtin/Lambda/Import → `None`.
  - Methods (P2) : index par `(class, method)`.
  - Fields (P2) : index par `(class, field_index)`.
  - Cross-file (P3) : workspace index.

### §3.8 `textDocument/prepareRename`

- **R** : retourner `RangeWithPlaceholder` validant que le symbole sous le curseur peut être renommé.
- **Arbre** :
```
prepare_rename(uri, pos)
 ├── (mêmes 5 premières étapes)
 ├── target = classify_cursor(hir, node)?
 ├── if target is non-renameable (Method/Field/Builtin/stdlib): return None
 ├── name = providers::resolve::identifier_at_node(rope, expr.span)
 │            -- LE FIX du BUG-LSP-03 : slice le rope par mot
 ├── return RangeWithPlaceholder { range: expr.span→range, placeholder: name }
```
- **Note** : `identifier_at_node` doit lire le rope, pas le HIR (qui ne porte plus le nom raw côté `Local`).

### §3.9 `textDocument/rename`

- **R** : produire un `WorkspaceEdit` avec toutes les occurrences renommées.
- **Arbre** :
```
rename(uri, pos, new_name)
 ├── if !is_valid_identifier(new_name): Err(InvalidParams)
 ├── (mêmes 5 premières étapes)
 ├── target = classify_cursor(hir, node)?
 ├── refuse_if_synthetic(target)?  -- via naming::is_synthetic_user_function
 ├── refuse_if_stdlib(target)?     -- via span.source().is_anonymous()
 ├── spans = ReferenceIndex::lookup(target, include_decl=true)
 ├── for each span: edits.push(TextEdit { range: span→range, new_text: new_name })
 ├── if edits.is_empty(): return None
 └── return WorkspaceEdit { changes: {uri: edits}, ... }
```
- **Path** : conflit avec un identifier existant dans le même scope → **détection sema-side** (sema doit exposer `HirProgram::would_collide(target, new_name, scope) -> bool`). Si oui : `Err(InvalidParams { message })`.

### §3.10 `textDocument/completion`

- **R** : retourner une liste filtrée par le contexte syntaxique sous le curseur.
- **Arbre** :
```
completion(uri, pos, context)
 ├── doc = Session::get(uri)?
 ├── report = doc.snapshot_for_read()  -- fallback last_clean toléré
 ├── ctx = providers::completion_context::detect(rope, pos)
 │     ├── AfterDot { receiver_expr }     -- "obj.|"
 │     ├── AfterScopeRes { namespace }    -- "Type::|"
 │     ├── InImport { prefix }            -- "use std/|"
 │     ├── AfterNew                       -- "new |"
 │     ├── AfterColon                     -- "let x : |"
 │     └── BareIdent { prefix }           -- "fo|"
 ├── items = match ctx:
 │    ├── AfterDot(recv)        → handlers::completion::member::items_for(recv, hir)
 │    │                            ├── if recv is class T: T's methods + fields
 │    │                            ├── if recv is enum E: E's variants (rare via dot but tolerable)
 │    │                            └── if recv is string: stdlib string methods
 │    ├── AfterScopeRes(ns)     → handlers::completion::scoped::items_for(ns, hir)
 │    │                            ├── if ns is enum: variants
 │    │                            └── if ns is class: static methods (P2)
 │    ├── InImport(prefix)      → handlers::completion::stdlib::matching(prefix)
 │    ├── AfterNew              → all user classes + stdlib classes (Constructor-callable)
 │    ├── AfterColon            → types in scope (user + stdlib + primitives)
 │    └── BareIdent(prefix)     → keywords::starting_with(prefix)
 │                                + identifier::user_symbols_in_scope(hir, prefix)
 │                                + stdlib::prelude_symbols(prefix)
 ├── ranked = handlers::completion::ranking::by_relevance(items, ctx)
 └── return CompletionResponse::Array(ranked)
```
- **Path** :
  - HIR pas dispo → tomber sur "BareIdent" et ne renvoyer que keywords + stdlib prelude.
  - Curseur dans une string literal / commentaire → `[]`.
  - Curseur dans un import → seulement stdlib paths.

### §3.11 `textDocument/signatureHelp`

- **R** : afficher la signature de l'appel englobant, avec le param actif highlighté.
- **Arbre** :
```
signature_help(uri, pos)
 ├── (resolve as in hover)
 ├── call_hit = find_enclosing_call(hir, source_id, offset)?
 ├── callee = providers::resolve::callable_function(call_hit.call.target, hir)?
 ├── active = compute_active_param(rope, call_hit.span, offset)
 │            -- LE FIX du BUG-LSP-04 : compter virgules dans le rope entre '(' et offset
 ├── label = render::signature_label(callee, hir)   -- via pretty_type
 ├── params = callee.params.map(|p| ParameterInformation { ... })
 ├── doc = doc_comments::for_function(rope, callee.span)
 └── return SignatureHelp { signatures: vec![..], active_signature: 0, active_parameter: Some(active) }
```

### §3.12 `textDocument/inlayHint`

- **R** : afficher le type inféré devant `=` pour les `let` dans la fenêtre visible.
- **Arbre** :
```
inlay_hints(uri, range)
 ├── visible = range_to_byte_range(rope, range)
 ├── for each HirStmt::VariableDecl in HIR where stmt.span ∩ visible:
 │    ├── if decl.has_explicit_type_annotation: continue  -- new sema flag
 │    ├── eq_offset = find_eq_after(rope, decl.local_span)  -- not after type bounds!
 │    ├── ty_str = sema::pretty::pretty_type(&hir.types, &decl.ty)
 │    └── push InlayHint { position: eq_offset→Position, label: ": "+ty_str+" " }
 └── return hints
```
- **Path** : pattern decl (P2 — pas encore lowered), function params (P2), closure params (P3 — gated).

### §3.13 `textDocument/documentSymbol`

- **R** : produire l'outline hiérarchique.
- **Arbre** :
```
document_symbols(uri)
 ├── for type in hir.types:
 │    if type is Class: emit DocumentSymbol with nested methods + fields
 │    if type is Struct: emit with nested fields
 │    if type is Enum: emit with nested variants
 │    if type is Interface: emit with nested method sigs
 │    if type is Alias: skip
 ├── for fn in hir.functions where fn.kind == Free && !is_synthetic(fn):
 │      emit DocumentSymbol
 └── return Nested(symbols)
```
- **Path** : type sans span propre — devrait être résolu par BUG-LSP-05 fix.

### §3.14 `workspace/symbol`

- **R** : fuzzy-match sur l'ensemble du workspace.
- **Arbre** :
```
workspace_symbol(query)
 ├── needle = query.to_lowercase()
 ├── results = WorkspaceIndex::fuzzy_match(needle, limit=200)
 │             -- index pré-construit, scan O(n_symbols) avec scoring
 └── return results
```
- **Path** : query vide → top 200 symbols par ordre alphabétique. Index non encore prêt → fallback sur open docs comme aujourd'hui.

### §3.15 `textDocument/semanticTokens/full`

- **R** : produire la liste delta-compressée de tokens classifiés.
- **Arbre** :
```
semantic_tokens(uri)
 ├── walk HIR collecting RawToken { span, ty }
 │    -- IMPORTANT: utiliser callee_span pour Call (BUG-LSP-11 fix)
 ├── filter spans single-line
 ├── sort by (line, char)
 └── encode delta-compressed
```

### §3.16 `textDocument/codeAction`

- **R** : retourner les quick-fixes applicables aux diagnostics du contexte.
- **Arbre** :
```
code_action(uri, range, context)
 ├── doc = Session::get(uri)?
 ├── hir = doc.snapshot_hir_with_fallback()?
 ├── for diag in context.diagnostics:
 │    code = diag.code?
 │    actions = match code:
 │      "E0002" → e0002_undefined::actions(diag, hir, uri)
 │      "E0014" → e0014_undefined_type::actions(diag, hir, uri)
 │      "E0015" → e0015_method::actions(diag, hir, uri)
 │      "E0016" → e0016_field::actions(diag, hir, uri)
 │      "E0017" → e0017_namespace::actions(diag, hir, uri)
 │      "E0001" (string_concat) → stringify_concat::actions(diag, hir, uri)
 │      "E0002" (stdlib_type_needs_use) → stdlib_use::actions(diag, hir, uri)
 │      ...
 │      _      → []
 └── return actions
```

### §3.17 Stratégie d'invalidation incrémentale

Tant qu'on n'a pas Salsa (Phase 5 roadmap) :

1. **Debounce 150 ms par URI.** Annulation propre via `tokio::select! { _ = sleep => analyze, _ = cancel_rx => return }`.
2. **Rope edit incrémental** mais re-pipeline complet de sema. Acceptable jusqu'à ~3 kLOC.
3. **AnalysisReport derrière `Arc`** ; les handlers clonent l'`Arc` (refcount bump) et ne lockent rien pendant l'exécution.
4. **Swap atomique** via `RwLock<AnalysisSlot>::write` une seule fois en fin de pipeline.
5. **Workspace index** rebuild différé (`tokio::time::sleep(500ms)` après le dernier `didChange` qui réussit).
6. **Filesystem watcher** (P2) : `workspace/didChangeWatchedFiles` côté serveur + `notify` crate côté FS pour les fichiers non-open. Invalide les entrées correspondantes dans le workspace index.

### §3.18 Cas pathologiques couverts (par design)

| Cas | Comportement attendu |
|---|---|
| Fichier 5 kLOC, re-analyze en cours, hover demandé | Lit `last_clean` (offsets périmés) ; si nœud demandé absent → `None`. P0 : ne jamais bloquer plus de 5ms côté handler. |
| 100 keystrokes en 1s | 1 seul re-analyze (debounce). Pas de queue qui grossit. |
| Parse error pur (`fn main() : void { `) | `current.analysis == None`, `last_clean` intact. Diagnostics publiés. Handlers fallback. |
| Edit pendant requête en cours | Requête termine sur l'`Arc<AnalysisReport>` clone qu'elle a pris au début (snapshot). Pas de race. |
| Document fermé pendant requête | Requête termine sur le `Arc` cloné ; le client recevra la réponse, l'éditeur l'ignorera (URI fermée). |
| Panic dans un handler | `catch_unwind` retourne fallback ; log stderr ; `client.show_message_log(Warning, ...)` notification. Le serveur survit. |
| Stdlib bytes corrompus au démarrage | `stdlib()` retourne `&StdlibMetadata::empty()` au lieu de panic ; log Warning ; LSP démarre dégradé (pas de completion stdlib). |
| URI non-`file://` (untitled buffer, vscode-remote) | Accepté ; `path()` reste valide pour SourceMap. |
| Caractère UTF-8 multi-byte avant le curseur | Position converte via `position::to_byte_offset` utf16-aware ; offset correct. |
| Cross-file reference (P3) | Workspace index lookup. |
| Fichier de 50 MB ouvert | Refus : `did_open` retourne `[]` diagnostics et log warning "file too large". Seuil constant à 1 MB. |

---

## §4 Plan d'implémentation ordonné

Chaque étape compile, passe les tests existants, et apporte une smoke test bash.

### Étape 0 — Préparation (refactor structurel pur, zéro changement de comportement)

1. Créer le squelette `src/server/`, `src/session/`, `src/cache/`, `src/conversion/`, `src/providers/`, `src/handlers/`, `src/naming/`, `src/indexing/`.
2. Déplacer les fichiers existants vers leurs nouveaux emplacements en re-exportant via `lib.rs` pour ne pas casser les tests :
   - `analysis.rs` → `cache/analysis.rs` (re-export `pub use cache::analysis::*` dans `lib.rs`)
   - `document.rs` → `session/document.rs`
   - `conversions.rs` → `conversion/` (split en `position.rs` + `range.rs`)
   - `hover.rs` → `handlers/info/hover.rs`
   - `goto.rs` → `handlers/navigation/goto_definition.rs`
   - `completion.rs` → `handlers/completion/mod.rs` (à scinder en étape 4)
   - etc.
3. Créer `constants.rs` avec :
   - `pub const AXLE_SOURCE: &str = "axle";` (déplacée depuis `diagnostics.rs:16`)
   - `pub const SUPPORTED_FILE_EXTENSION: &str = "axle";`
   - Toutes les capabilities en constantes typées (cf. §6.2).
4. Créer `naming/helpers.rs` avec :
   ```rust
   pub fn is_synthetic_user_function(f: &HirFunction) -> bool {
       use axle_hir::naming::{CTOR_SUFFIX, DTOR_SUFFIX};
       f.name.contains(CTOR_SUFFIX) || f.name.contains(DTOR_SUFFIX)
   }
   pub fn is_user_visible_span(span: Span) -> bool {
       !span.source().is_anonymous() && !span.is_synthetic()
   }
   ```
5. Remplacer les 4 occurrences `f.name.contains("::__")` par `is_synthetic_user_function(f)`.

**Smoke test :**
```bash
cargo test -p axle_lsp
cargo test --workspace
[ $? -eq 0 ] && echo "stage 0 OK"
```

### Étape 1 — Robustesse (P0 panics + UTF-16)

1. **Remplacer `stdlib.rs:19` `.expect()`** par `Result<&StdlibMetadata, &'static str>` + `OnceLock` qui mémorise l'erreur. `stdlib()` retourne un blob vide en cas d'échec et log un Warning.
2. **`conversion/position.rs`** — implémenter `position_to_byte_offset(rope, pos) -> Option<u32>` utf16-aware :
   ```rust
   pub fn position_to_byte_offset(rope: &Rope, pos: Position) -> Option<u32> {
       let line = rope.get_line(pos.line as usize)?;
       let line_str = line.as_str()?;  // ropey line is single chunk for small lines
       let mut bytes = 0u32;
       let mut units = 0u32;
       for c in line_str.chars() {
           if units >= pos.character { break; }
           units += c.len_utf16() as u32;
           bytes += c.len_utf8() as u32;
       }
       let line_start = u32::try_from(rope.line_to_byte(pos.line as usize)).ok()?;
       Some(line_start + bytes)
   }
   ```
3. Test : `tests/utf16.rs` couvrant hover sur identifier après un `é` ou un emoji.

**Smoke test :**
```bash
cargo test -p axle_lsp utf16
grep -rn "\.unwrap()\|\.expect(\|panic!" crates/axle_lsp/src/ | grep -v "^.*//" | grep -v "tests"
[ $? -eq 1 ] && echo "no panics outside tests"
```

### Étape 2 — Fallback `last_clean` partout (BUG-LSP-07)

1. `DocumentState::snapshot_for_read() -> Snapshot` :
   ```rust
   pub struct Snapshot {
       pub rope: Arc<Rope>,
       pub current: Option<Arc<AnalysisReport>>,
       pub last_clean: Option<Arc<Analysis>>,
       pub version: i32,
   }
   ```
2. Chaque handler `hover/goto/references/rename/signature_help/inlay_hints/semantic_tokens/document_symbols` prend un `Snapshot` au lieu d'un `&Document`.
3. Si `current.analysis.is_none()` et offsets stables (heuristique : "last_clean.version == current.version - 1 sans edit destructeur") → consulter `last_clean`.

**Smoke test :**
```bash
cargo test -p axle_lsp handlers
# manuel: ouvrir un fichier, casser la syntaxe, hover doit toujours répondre
```

### Étape 3 — Sema → LSP API stable

Côté `axle_sema` (PRs séparées, à valider d'abord) :

1. **Ajouter `span: Span`** à chaque `HirTypeDef::*` (`Struct`, `Class`, `Interface`, `Enum`, `Alias`) — réutilise le span de la déclaration AST déjà disponible dans `ClassDecl`/`StructDecl`.
2. **Ajouter `callee_span: Span`** à `HirCallExpr` — span de l'identifier seul (extrait par sema au lowering depuis `ExpressionKind::FunctionCall { callee, .. }`).
3. **Ajouter `AnalyzeOptions::for_lsp(stdlib_meta)`** — wrapper sur `with_stdlib(stdlib).with_inline_trivial(false)` et qui passe `PipelineConfig::for_lsp()` à pipeline.
4. **Ajouter `HirProgram::resolve_method(class: TypeId, method: MethodId) -> Option<&HirFunction>`** — encapsule l'invariant `MethodId.0` indexe `methods`.
5. **Ajouter `SemanticError::data`** — `HashMap<&'static str, String>` ou enum typé pour les charges structurées (`affected_name`, `expected`, `found`, etc.).

Côté LSP :

6. Brancher `goto::type_span` sur `hir.types[id].span` direct.
7. Brancher `semantic_tokens` sur `call.callee_span`.
8. Brancher `signature_help::resolve_callee` sur `hir.resolve_method(...)`.
9. Brancher `code_actions::e0002_undefined` sur `diag.data["affected_name"]` au lieu de parser le message.
10. Brancher `analysis.rs::analyze_once` sur `AnalyzeOptions::for_lsp(&stdlib)`.

**Smoke test :**
```bash
cargo test -p axle_sema   # invariants doivent passer
cargo test -p axle_lsp
# manuel: goto sur "class Foo" doit landing sur la ligne du class, pas sur le premier champ
```

### Étape 4 — Completion contextuelle (P0 §1.7)

1. `providers/completion_context.rs` — détecter le contexte par scan du rope avant le curseur :
   ```rust
   pub enum CompletionContext {
       AfterDot { receiver_text: String, receiver_end: u32 },
       AfterScopeRes { namespace_text: String },
       InImport { prefix: String },
       AfterNew,
       AfterColon,
       BareIdent { prefix: String },
       InString,
       InComment,
   }
   ```
2. Splitter `handlers/completion/` :
   - `keyword.rs` (KEYWORDS const + filter par prefix)
   - `identifier.rs` (user symbols in scope ; scope = function/block AST-derived)
   - `member.rs` (résout `receiver_text` en `HirType` via re-analyze partial OU via re-resolve sur HIR existant)
   - `scoped.rs` (résout `namespace_text` en `TypeId`, liste les variants)
   - `stdlib.rs` (prelude + match prefix)
   - `snippets.rs` (templates : `fn|`, `class|`, `for|`)
   - `ranking.rs` (sortBy : keyword < user-local < user-fn < stdlib)
3. **Important** : la résolution de `receiver_text` doit passer par sema, pas par re-lex/re-parse local. Approach : trouver le `HirExpr` dont `span.end == receiver_end` et utiliser son `ty`.

**Smoke test :**
```bash
cat > /tmp/comp.axle <<'EOF'
fn main() : void {
    let s : string = "hello";
    s.|
}
EOF
# Le handler completion doit retourner uniquement les méthodes de `string`
```

### Étape 5 — Code actions (couverture E0014/E0015/E0016/E0017/stdlib_use)

1. Pour chaque code, un fichier `handlers/refactor/code_actions/<code>.rs`.
2. Chaque fichier expose `pub fn actions(diag, hir, uri) -> Vec<CodeAction>`.
3. **E0002 stdlib_type_needs_use** : extraire le module path depuis `diag.data["module_path"]`, émettre une action "Add `use std/x::Foo;`" qui insère la ligne en début de fichier (après les autres `use`).
4. **E0014** : Levenshtein sur user types + stdlib types.
5. **E0015** : Levenshtein sur les méthodes de `data["receiver_type"]`.
6. **E0016** : Levenshtein sur les champs de `data["receiver_type"]`.
7. **E0017** : Levenshtein sur les namespaces.

**Smoke test :**
```bash
# fichier avec une faute de frappe sur "Strig" (au lieu de "String")
# code_action doit proposer "Replace `Strig` with `String`"
```

### Étape 6 — Sync incrémentale + debounce

1. `did_change` passe en `INCREMENTAL` via `TextDocumentSyncKind::INCREMENTAL`.
2. `Document::apply_edits(changes: &[TextDocumentContentChangeEvent])` — applique les edits au rope.
3. `session/debounce.rs` :
   ```rust
   pub struct Debouncer {
       pending: DashMap<Url, JoinHandle<()>>,
   }
   impl Debouncer {
       pub fn schedule_analyze(&self, uri: Url, delay: Duration, work: impl Future + Send + 'static) {
           if let Some(prev) = self.pending.remove(&uri) { prev.1.abort(); }
           let handle = tokio::spawn(async move {
               tokio::time::sleep(delay).await;
               work.await;
           });
           self.pending.insert(uri, handle);
       }
   }
   ```

**Smoke test :** flood 100 didChange en 200ms via un script Python ; vérifier qu'un seul `analyze_once` se déclenche (instrumentation via `tracing::info!` count).

### Étape 7 — ReferenceIndex (P2)

1. `indexing/reference_index.rs` :
   ```rust
   pub struct ReferenceIndex {
       by_local: HashMap<(FunctionId, LocalId), Vec<Span>>,
       by_param: HashMap<(FunctionId, ParamId), Vec<Span>>,
       by_function: HashMap<FunctionId, Vec<Span>>,
       by_method: HashMap<(TypeId, MethodId), Vec<Span>>,
       by_field: HashMap<(TypeId, u32), Vec<Span>>,
   }
   impl ReferenceIndex {
       pub fn build(hir: &HirProgram) -> Self { ... }
       pub fn lookup(&self, target: RefTarget) -> &[Span] { ... }
   }
   ```
2. Construit à la fin d'`analyze_once` et stocké sur `AnalysisReport`.
3. `references_at` consulte l'index au lieu de walker.

### Étape 8 — Workspace crawl + symbol index (P2)

1. `indexing/workspace_crawl.rs` — au moment d'`initialize`, parser tous les `.axle` du workspace via `walkdir`.
2. `indexing/symbol_index.rs` — `HashMap<String, Vec<(Url, Span)>>`.
3. `workspace/didChangeWatchedFiles` — invalide les entrées modifiées.

### Étape 9 — Features manquantes P2

1. `textDocument/documentHighlight` — variante allégée de `references` (single-file).
2. `textDocument/foldingRange` — scan AST/HIR pour les blocs, classes, fns, match-arms.
3. `textDocument/semanticTokens/range` — passer `range: Some(true)` dans capabilities.
4. Hover : lire les doc-comments depuis le rope avant le span de la fn/class.

### Étape 10 — Features P3 (annoncées feature by feature)

`textDocument/declaration`, `typeDefinition`, `implementation`, `prepareCallHierarchy`, `prepareTypeHierarchy`, `documentLink`, `codeLens`, `linkedEditingRange`, `selectionRange`, `semanticTokens/delta`, refactor code-actions (extract function).

### Étape 11 — Bench + targets de perf

1. Créer `tests/pathological.rs` :
   - 1 kLOC fichier généré
   - 5 kLOC fichier généré
   - mesurer p50/p99 de hover/completion via `std::time::Instant`
2. Target : completion p99 < 50ms sur 5 kLOC (cf. brief utilisateur).

---

## §5 Invariants LSP ↔ sema

### §5.1 Ce que le LSP peut présumer sur le HIR sortant de sema

| Invariant | Conséquence côté LSP |
|---|---|
| **HIR-builder mode `for_lsp`** désactive `inline_trivial`, `dce`, `peephole`, `strength_reduce` (`.claude/docs/sema/pipeline/config.md:31`) | Les `Call` originaux survivent. Pas de fold de `2+3` en `5`. Pas de `Mul(x,2)` rewritten en `Shl(x,1)`. → Hover sur `2+3` affiche bien "arithmetic expression" et `signature_help` voit chaque `Call`. |
| **Erreurs triées par `(span.start, code)`** (`hir_builder/mod.rs:345-347`) | Le LSP peut publier les diagnostics dans l'ordre reçu. |
| **`HirExpr.ty` est toujours présent**, jamais `Inferred`/`Error` après `Ok(_)` (`axle_hir/src/expr/mod.rs:8-10`) | Pas de check `ty.is_some()` dans le LSP. Mais : si sema retourne `Err`, **tout le HIR est perdu** — le LSP n'a alors que `last_clean`. |
| **`HirExprKind::Error` peut apparaître** si sema a continué après une erreur sur un sous-noeud | Le LSP doit gérer `Error` partout (hover : "compile error here", goto : `None`). |
| **`MethodId.0` indexe directement `HirTypeDef::Class.methods`** (`remaining.md:660-661`, invariant tripwire) | Code LSP qui dépend de ce mapping doit passer par `HirProgram::resolve_method` (à ajouter, cf. §4 étape 3). |
| **`functions[fid.0].id == fid`** (`program/mod.rs:34`) | Indexation directe par `fid.0 as usize` valide. |
| **`HirNodeId` stable au sein d'un seul `HirProgram`** ; **pas stable cross-edit** (`.claude/roadmap/lsp-roadmap.md:18-22`) | Aucun cache de `HirNodeId` ne survit à un re-pipeline. Tout cache doit ré-indexer post-analyze. |
| **Spans avec `SourceId::ANONYMOUS`** = nodes synthétiques (ctors, dtors, défaut returns, etc.) (`axle_diagnostics/source.rs:21-32`) | Le LSP skip les nodes anonymes pour outline, navigation, rename. |
| **`SpanIndex::smallest_enclosing` cherche par offset croissant en remontant** (`axle_sema/src/span_index.rs:66-94`) | O(log n + depth). Pas d'option-1 pré-fetching. |
| **Stdlib metadata immuable post-démarrage** (cf. `OnceLock`) | Cache safe à mémoriser une fois. |
| **`HirCallTarget::Lambda` et `Import` acceptés par sema, rejetés par codegen** (`expr/call_target.rs:13-21`) | Le LSP doit les gérer (`Lambda` futur) — ne pas planter sur `None` silencieux. |
| **`AnalyzeOptions::for_user().with_inline_trivial(false)` ne désactive PAS toutes les transforms LSP-hostile**. Seul `for_lsp()` le fait via `PipelineConfig::for_lsp()` (`.claude/docs/sema/pipeline/config.md`) | LSP doit utiliser `for_lsp()` — pas un alias chaîné qui passe à côté. |

### §5.2 Ce que sema doit exposer (API publique nouvelle ou stabilisée)

Liste exhaustive de la nouvelle surface publique sema requise par le LSP :

```rust
// axle_sema (lib.rs)
pub use hir_builder::AnalyzeOptions;

impl<'a> AnalyzeOptions<'a> {
    /// LSP preset — désactive les transforms qui rewritent le HIR
    /// (inline_trivial, dce, peephole, strength_reduce) tout en
    /// gardant les analyses read-only (may_throw, purity, etc.).
    pub fn for_lsp(meta: &'a StdlibMetadata) -> Self { ... }
}

// axle_sema::pretty — déjà existant, à utiliser
pub fn pretty_type(types: &[(TypeId, HirTypeDef)], ty: &HirType) -> String;
pub fn pretty_type_id(types: &[(TypeId, HirTypeDef)], id: TypeId) -> String;
pub fn type_name(types: &[(TypeId, HirTypeDef)], id: TypeId) -> Option<&str>;

// axle_hir nouveaux champs — enabler sema landé ; rewiring LSP encore ouvert
pub struct HirTypeDef::Class { ..., pub span: Span }      // ✅ enabler landé
pub struct HirTypeDef::Struct { ..., pub span: Span }     // ✅ enabler landé
pub struct HirTypeDef::Interface { ..., pub span: Span }  // ✅ enabler landé
pub struct HirTypeDef::Enum { ..., pub span: Span }       // ✅ enabler landé
pub struct HirTypeDef::Alias { ..., pub span: Span }      // ✅ enabler landé
pub struct HirCallExpr { ..., pub callee_span: Span }     // ✅ enabler landé (callee_span/name_span)

// axle_hir nouvelles méthodes
impl HirProgram {
    pub fn resolve_method(&self, class: TypeId, method: MethodId) -> Option<&HirFunction>; // ✅ enabler landé
    pub fn type_def_span(&self, id: TypeId) -> Option<Span>;                               // ✅ enabler landé
    pub fn would_collide(&self, target: RefTarget, new_name: &str) -> bool;
    pub fn scope_at(&self, fn_id: FunctionId, offset: u32) -> ScopeInfo;
}

// axle_sema::error — charge structurée pour les codes navigables
pub struct SemanticError {
    ..., 
    pub data: SemanticErrorData,  // NEW
}
pub enum SemanticErrorData {
    None,
    UndefinedName { name: String, candidates_hint: Option<String> },
    StdlibTypeNeedsUse { name: String, module_path: String },
    MethodNotFound { receiver_type: String, method: String },
    FieldNotFound { receiver_type: String, field: String },
    TypeMismatch { expected: String, found: String },
    StringConcatNonString { wrapper_suggestion: &'static str },
    // ...
}

// axle_diagnostics::Span — helper pour le LSP
impl Span {
    /// True iff this span maps to user-typed source bytes (not anonymous,
    /// not RuntimeSynth, not Inherited).
    pub fn is_user_typed(self) -> bool;
}
```

Aucune de ces additions ne touche au codegen (R-06 préservé). Toutes sont des extensions retro-compatibles côté sema/hir.

### §5.3 Ce que le LSP doit garantir en retour

- **Aucune logique sémantique** : pas de type-checking, pas de symbol resolution, pas de méthode lookup. Tout passe par `axle_sema` et `axle_hir`.
- **Aucune dépendance sur `axle_codegen`** (R-06).
- **Diagnostics identiques à sema** : mêmes codes E0xxx, mêmes spans, mêmes messages. Le LSP est un transcodeur `SemanticError → lsp_types::Diagnostic`, pas une source.
- **Stdout exclusivement pour JSON-RPC** (`.claude/docs/lsp-roadmap.md:53-54`).
- **No panic outside tests** (R rule + `remaining.md:673-674`).

---

## §6 Annexes

### §6.1 Capabilities LSP déclarées (cible)

```rust
// constants/capabilities.rs
pub const SUPPORTED_FILE_EXTENSION: &str = "axle";
pub const AXLE_DIAGNOSTIC_SOURCE: &str = "axle";

pub fn build() -> ServerCapabilities {
    ServerCapabilities {
        text_document_sync: Some(TextDocumentSyncCapability::Kind(
            TextDocumentSyncKind::INCREMENTAL,
        )),
        hover_provider: Some(HoverProviderCapability::Simple(true)),
        completion_provider: Some(CompletionOptions {
            resolve_provider: Some(true),
            trigger_characters: Some(vec![".".into(), ":".into(), "/".into()]),
            all_commit_characters: None,
            work_done_progress_options: WorkDoneProgressOptions::default(),
            completion_item: Some(CompletionOptionsCompletionItem {
                label_details_support: Some(true),
            }),
        }),
        signature_help_provider: Some(SignatureHelpOptions {
            trigger_characters: Some(vec!["(".into(), ",".into()]),
            retrigger_characters: Some(vec![",".into()]),
            work_done_progress_options: WorkDoneProgressOptions::default(),
        }),
        declaration_provider: Some(DeclarationCapability::Simple(true)),
        definition_provider: Some(OneOf::Left(true)),
        type_definition_provider: Some(TypeDefinitionProviderCapability::Simple(true)),
        implementation_provider: Some(ImplementationProviderCapability::Simple(true)),
        references_provider: Some(OneOf::Left(true)),
        document_highlight_provider: Some(OneOf::Left(true)),
        document_symbol_provider: Some(OneOf::Left(true)),
        workspace_symbol_provider: Some(OneOf::Left(true)),
        code_action_provider: Some(CodeActionProviderCapability::Options(CodeActionOptions {
            code_action_kinds: Some(vec![
                CodeActionKind::QUICKFIX,
                CodeActionKind::REFACTOR,
                CodeActionKind::REFACTOR_EXTRACT,
                CodeActionKind::REFACTOR_INLINE,
                CodeActionKind::SOURCE,
                CodeActionKind::SOURCE_ORGANIZE_IMPORTS,
            ]),
            resolve_provider: Some(true),
            work_done_progress_options: WorkDoneProgressOptions::default(),
        })),
        code_lens_provider: None,                          // P3
        document_link_provider: Some(DocumentLinkOptions { // P3
            resolve_provider: Some(false),
            work_done_progress_options: WorkDoneProgressOptions::default(),
        }),
        document_formatting_provider: None,                // P3 gated on axle_fmt
        document_range_formatting_provider: None,          // idem
        document_on_type_formatting_provider: None,        // idem
        rename_provider: Some(OneOf::Right(RenameOptions {
            prepare_provider: Some(true),
            work_done_progress_options: WorkDoneProgressOptions::default(),
        })),
        folding_range_provider: Some(FoldingRangeProviderCapability::Simple(true)),
        selection_range_provider: Some(SelectionRangeProviderCapability::Simple(true)),
        linked_editing_range_provider: None,               // P3
        call_hierarchy_provider: Some(CallHierarchyServerCapability::Simple(true)),
        type_hierarchy_provider: None,                     // P3
        semantic_tokens_provider: Some(
            SemanticTokensServerCapabilities::SemanticTokensOptions(SemanticTokensOptions {
                legend: SemanticTokensLegend {
                    token_types: semantic_tokens::TOKEN_TYPES.to_vec(),
                    token_modifiers: semantic_tokens::TOKEN_MODIFIERS.to_vec(),
                },
                range: Some(true),
                full: Some(SemanticTokensFullOptions::Delta { delta: Some(true) }),
                work_done_progress_options: WorkDoneProgressOptions::default(),
            }),
        ),
        moniker_provider: None,
        inline_value_provider: None,
        inlay_hint_provider: Some(OneOf::Right(InlayHintServerCapabilities::Options(
            InlayHintOptions {
                resolve_provider: Some(false),
                work_done_progress_options: WorkDoneProgressOptions::default(),
            },
        ))),
        diagnostic_provider: None,  // push-based via publish_diagnostics
        workspace: Some(WorkspaceServerCapabilities {
            workspace_folders: Some(WorkspaceFoldersServerCapabilities {
                supported: Some(true),
                change_notifications: Some(OneOf::Left(true)),
            }),
            file_operations: None,
        }),
        ..ServerCapabilities::default()
    }
}
```

### §6.2 Constantes centralisées à créer (`constants.rs`)

```rust
//! Toutes les strings hardcodées du crate axle_lsp.

// === LSP "source" string ===
pub const DIAGNOSTIC_SOURCE: &str = "axle";

// === File extension ===
pub const SUPPORTED_EXTENSION: &str = "axle";
pub const SUPPORTED_LANGUAGE_ID: &str = "axle";

// === Server info ===
pub const SERVER_NAME: &str = "axle-lsp";

// === Defaults ===
pub const DEBOUNCE_MS: u64 = 150;
pub const MAX_OPEN_FILE_BYTES: usize = 1_024 * 1_024; // 1 MiB
pub const MAX_WORKSPACE_SYMBOL_RESULTS: usize = 200;
pub const MAX_LEVENSHTEIN_DISTANCE: usize = 3;
pub const MAX_SUGGESTION_COUNT: usize = 3;
pub const COMPLETION_TRIGGER_DOT: &str = ".";
pub const COMPLETION_TRIGGER_SCOPE: &str = ":";
pub const COMPLETION_TRIGGER_SLASH: &str = "/";
pub const SIGNATURE_TRIGGER_OPEN_PAREN: &str = "(";
pub const SIGNATURE_TRIGGER_COMMA: &str = ",";

// === Markdown rendering ===
pub const HOVER_CODE_FENCE_LANG: &str = "axle";
pub const HOVER_TYPE_PREFIX: &str = "";
pub const HOVER_KIND_PREFIX: &str = "**";
pub const HOVER_KIND_SUFFIX: &str = "**";

// === Keywords (from completion.rs:19-61) ===
pub const KEYWORDS: &[&str] = &[
    "let", "const", "fn", "return", "if", "else", "while", "do",
    "for", "in", "of", "break", "continue", "class", "struct",
    "enum", "interface", "extends", "implements", "throw", "throws",
    "try", "catch", "finally", "new", "null", "true", "false",
    "this", "self", "async", "await", "spawn", "match", "mut",
    "own", "shared", "pub", "private", "protected", "use",
];

// === Internal error messages (LSP-side, distinct from user-facing sema errors) ===
pub mod internal {
    pub const UNKNOWN_DOCUMENT: &str = "Document not tracked by LSP";
    pub const HANDLER_PANIC: &str = "Internal LSP handler panic";
    pub const STDLIB_LOAD_FAILED: &str = "Stdlib metadata could not be loaded";
    pub const FILE_TOO_LARGE: &str = "File exceeds maximum supported size";
    pub const NEW_NAME_INVALID: &str = "is not a valid Axle identifier";
    pub const RENAME_SYNTHETIC: &str = "Cannot rename compiler-synthesised functions";
    pub const RENAME_NON_RENAMEABLE: &str =
        "This symbol cannot be renamed — only locals, parameters, and user-defined functions are supported";
}

// === Semantic token type indices (mirror of TOKEN_TYPES order) ===
pub mod tokens {
    use tower_lsp::lsp_types::SemanticTokenType;
    pub const TOKEN_TYPES: &[SemanticTokenType] = &[
        SemanticTokenType::VARIABLE,
        SemanticTokenType::PARAMETER,
        SemanticTokenType::FUNCTION,
        SemanticTokenType::METHOD,
        SemanticTokenType::PROPERTY,
        SemanticTokenType::TYPE,
        SemanticTokenType::STRING,
        SemanticTokenType::NUMBER,
        SemanticTokenType::KEYWORD,
        SemanticTokenType::CLASS,
        SemanticTokenType::INTERFACE,
        SemanticTokenType::ENUM,
        SemanticTokenType::ENUM_MEMBER,
        SemanticTokenType::MACRO,
        SemanticTokenType::COMMENT,
    ];
    pub const T_VARIABLE: u32 = 0;
    pub const T_PARAMETER: u32 = 1;
    pub const T_FUNCTION: u32 = 2;
    pub const T_METHOD: u32 = 3;
    pub const T_PROPERTY: u32 = 4;
    pub const T_TYPE: u32 = 5;
    pub const T_STRING: u32 = 6;
    pub const T_NUMBER: u32 = 7;
    pub const T_KEYWORD: u32 = 8;
    pub const T_CLASS: u32 = 9;
    pub const T_INTERFACE: u32 = 10;
    pub const T_ENUM: u32 = 11;
    pub const T_ENUM_MEMBER: u32 = 12;
    pub const T_MACRO: u32 = 13;
    pub const T_COMMENT: u32 = 14;
}
```

### §6.3 Catalogue des erreurs internes du LSP

Ces erreurs ne sont **pas** des diagnostics utilisateur (ces derniers viennent intégralement de sema). Elles sont retournées au client LSP via `jsonrpc::Error` ou logguées sur stderr.

| Code interne | Variant | Quand | Action |
|---|---|---|---|
| `LSP-INT-001` | `UnknownDocument` | Handler appelé sur URI inconnue | `jsonrpc::Error { code: InvalidParams }` |
| `LSP-INT-002` | `HandlerPanic` | `catch_unwind` attrape un panic | log `error!` + `client.show_message_log(Warning)` + fallback value |
| `LSP-INT-003` | `StdlibLoadFailed` | `bincode::deserialize(STDLIB_METADATA)` échoue | log `error!` + `client.show_message(Error)` + stdlib vide |
| `LSP-INT-004` | `FileTooLarge` | `did_open` reçoit > 1 MiB | `client.show_message(Warning)` + ignore |
| `LSP-INT-005` | `InvalidIdentifier` | `rename` avec un nom non valide | `Err(jsonrpc::Error::invalid_params(...))` |
| `LSP-INT-006` | `RenameSynthetic` | `rename` ciblant un ctor/dtor | `Err(jsonrpc::Error::invalid_params(...))` |
| `LSP-INT-007` | `RenameNonRenameable` | `rename` ciblant stdlib / builtin / lambda | `Err(jsonrpc::Error::invalid_params(...))` |
| `LSP-INT-008` | `PositionOutOfBounds` | Conversion `Position` → byte offset hors fichier | `None` retourné (LSP convention) |
| `LSP-INT-009` | `AnalysisStillPending` | Handler appelé entre `didOpen` et fin de l'analyse initiale | `None` retourné, pas d'erreur |
| `LSP-INT-010` | `WorkspaceCrawlFailed` | Erreur de FS au crawl initial | log `warn!` + workspace dégradé (open docs uniquement) |
| `LSP-INT-011` | `WatcherSetupFailed` | `notify::Watcher` échoue | log `warn!` + pas de réaction aux changes externes |

### §6.4 Conventions de naming

| Catégorie | Convention | Exemple |
|---|---|---|
| Modules | `snake_case`, regroupés par catégorie (handlers/navigation, handlers/info, etc.) | `handlers::navigation::goto_definition` |
| Types publics | `PascalCase`, nom métier | `Snapshot`, `WorkspaceIndex`, `CompletionContext` |
| Handlers | `fn <verb>_at` ou `fn <verb>` | `hover_at(doc, pos)`, `references_at(doc, uri, pos, incl)`, `actions(doc, params)` |
| Providers (helpers transversaux) | `fn <noun>(...)` | `resolve::expr_at_cursor`, `render::signature_label` |
| Visitors privés | `<Action>Collector` ou `<Action>Locator` | `TokenCollector`, `HirNodeLocator` |
| Constants | `SCREAMING_SNAKE` regroupées en sous-modules | `tokens::T_VARIABLE`, `internal::UNKNOWN_DOCUMENT` |
| Méthodes builder | `with_<field>` retournant `Self` | `Snapshot::with_fallback(last_clean)` |
| Conversions | `<source>_to_<dest>` | `position_to_byte_offset`, `span_to_range` |
| Type-safe newtypes | déjà imposé par `axle_hir::ids` | `FunctionId`, `LocalId`, etc. |
| Booléens | `is_<adj>` / `has_<noun>` | `is_synthetic_user_function`, `has_doc_comment` |
| Helpers acceptant `&HirFunction` | `<verb>_<noun>(f: &HirFunction, ...)` | `signature_label(f, hir)`, `doc_comment_for(f, rope)` |

### §6.5 Tableau récapitulatif des fixes par étape

| Étape | Bugs / violations couverts | Lignes ajoutées (estim.) |
|---|---|---|
| 0 (refactor structurel) | VIOL-LSP-02 (constantes hardcodées), helpers dupliqués | ~500 (réorganisation pure) |
| 1 (robustesse) | BUG-LSP-01, BUG-LSP-02, BUG-LSP-08 | ~300 + tests UTF-16 |
| 2 (fallback last_clean) | BUG-LSP-07 | ~200 |
| 3 (sema → LSP API) | BUG-LSP-05, BUG-LSP-11, VIOL-LSP-01, VIOL-LSP-04 | ~150 LSP + ~400 sema |
| 4 (completion contextuelle) | P0 #4 (completion non contextuelle) | ~800 |
| 5 (code actions élargies) | P1 #11, BUG-LSP-06, VIOL-LSP-03 | ~600 + sema data structurée |
| 6 (sync incrémentale + debounce) | P0 #6 (lock contention), P1 #13 (FULL), P1 #15 (debounce), BUG-LSP-12 | ~400 |
| 7 (ReferenceIndex) | P2 #20 | ~300 |
| 8 (workspace crawl) | P2 #17, P1 #16 | ~600 |
| 9 (features P2) | P2 #18, #19, #21, #24, #25 | ~700 |
| 10 (features P3) | Liste P3 | échelonné par feature |
| 11 (bench) | Validation des targets | ~200 + harness |

### §6.6 Tests à ajouter

| Fichier | Couverture |
|---|---|
| `tests/utf16.rs` | Position avec é, emoji, idéogrammes — hover/goto/rename doivent landing correctement |
| `tests/concurrency.rs` | 100 didChange en 200ms = 1 analyze ; 2 hovers parallèles sur le même fichier ne se bloquent pas |
| `tests/pathological.rs` | Fichiers 1k / 5k LOC ; p99 hover < 50ms ; édition pendant analyse en cours |
| `tests/error_state.rs` | `last_clean` fallback : hover doit répondre pendant `current.analysis == None` |
| `tests/utf16_rename.rs` | Rename d'un identifier précédé d'un commentaire avec accent — vérifier que les TextEdit ranges sont en UTF-16 |
| `tests/code_actions/e0014.rs` | Suggestion sur faute de frappe sur un type user |
| `tests/code_actions/stdlib_use.rs` | Auto-insert `use std/io::Console;` quand `Console.println` est utilisé sans import |
| `tests/completion_context.rs` | `s.|` après une string ne renvoie que des méthodes string ; `let x : |` ne renvoie que des types |
| `tests/signature_help_active_param.rs` | Cursor entre arguments → bon `active_parameter` |
| `tests/no_panics.rs` | `grep` sur `unwrap`/`expect`/`panic!` hors `#[cfg(test)]` doit retourner 0 |

---

## §7 Récapitulatif exécutif (1 page)

**État actuel.** LSP MVP fonctionnel, 27 tests in-crate verts. Couvre les 12 méthodes LSP de base. Roadmap officielle "Phase 1-4 landed, Phase 5 = salsa" — partiellement vraie : plusieurs handlers ont des stubs ou des bugs latents que les tests existants ne touchent pas.

**Finalisé depuis cet audit.** Completion désormais contextuelle ; portée des tokens sémantiques corrigée (le `callee_span`/`name_span` ne colorie plus que l'identifiant de l'appel, pas les parens/args).

**Problèmes structurels prioritaires.**
1. UTF-16 cassé dans le sens LSP → byte offset (BUG-LSP-02). Affecte tout fichier non-ASCII.
2. `prepareRename` est un stub qui retourne `None` (BUG-LSP-03).
3. `.expect()` sur le chargement du stdlib (BUG-LSP-01).
4. ~~Completion non contextuelle (tous les keywords + tout le stdlib renvoyés peu importe le contexte).~~ ✅ **FINALISÉ** — completion désormais contextuelle.
5. Pendant chaque édition, 8 handlers sur 12 perdent leur réponse jusqu'à fin du re-pipeline (BUG-LSP-07).
6. `DashMap::get` tenu pendant tout le handler — sérialisation des requêtes parallèles.

**Drift architectural.**
- `format_type` réimplémenté dans LSP au lieu d'utiliser `axle_sema::pretty::pretty_type`. Surfaces divergentes (`HeapOwned` rendu `T*` côté sema, `own<T>` côté LSP).
- 4 occurrences de `"::__"` hardcodées au lieu d'`axle_hir::naming::CTOR_SUFFIX`.
- `code_actions::parse_undefined_name` parse le message texte généré par sema — couplage textuel direct.
- `PipelineConfig::for_lsp()` documenté mais jamais appelé par le LSP.
- Roadmap mentionne un debounce 150ms qui n'existe pas dans le code.

**Sema doit exposer (pour permettre le fix correct).**
- `AnalyzeOptions::for_lsp(stdlib)` (helper non chaîné).
- `span: Span` sur chaque `HirTypeDef::*`.
- `callee_span: Span` sur `HirCallExpr`.
- `HirProgram::resolve_method(class, method) -> Option<&HirFunction>`.
- `SemanticError::data: SemanticErrorData` enum typé pour les codes navigables.

**Plan en 11 étapes**, chacune compile + passe les tests existants + apporte un smoke test bash, du refactor structurel pur (étape 0) jusqu'aux features P3 (étape 10) et au harness de bench (étape 11). Cible perf : p99 hover/completion < 50ms sur 5 kLOC.

**Architecture cible** : 8 sous-dossiers thématiques sous `src/` (server, session, cache, indexing, conversion, naming, providers, handlers), aucun fichier > 350 LoC, aucun god `mod.rs`, toutes les strings centralisées dans `constants.rs`. Concurrence via `Arc<AnalysisReport>` + `RwLock<AnalysisSlot>` par document, locks jamais tenus pendant l'exécution d'un handler. Debounce 150ms par URI avec annulation propre via `JoinHandle::abort`.

**Layer compliance** : zéro dépendance sur `axle_codegen` (R-06 respecté), tout passe par `axle_sema` / `axle_hir` / `axle_diagnostics`. Le LSP n'est qu'un transcodeur HIR → LSP wire types.
