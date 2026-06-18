# Plan FINAL — Consolidation `axle_lsp` (révisé après audit du code réel, 2026-06-13)

> ⚠️ **Mise à jour 2026-06-15 — la majorité de ce plan est désormais LIVRÉE.**
> Vérification ligne-à-ligne du code actuel :
> - **Stream A** : A1 (UTF-16 semantic tokens via `span_to_lsp_range`), A4 (`ErrorCode::stable_id`/`from_stable_id`, consommé par `diagnostics.rs`/`code_actions.rs`), A5 (`SemanticErrorData` + champ `data`, désérialisé par `code_actions.rs`) → **FAITS**. Restent **A2** (ancrage inlay `find('=')`) et **A3** (SSOT `KEYWORDS`/`is_identifier` dans `axle_lexer`).
> - **Stream B** : B2 (documentHighlight Write), B3 (callHierarchy), B4 (declaration), B5 (didChangeWatchedFiles + crawl boot), B6 (pull diagnostics) → **FAITS**. B1 : range **fait** (`range: Some(true)`, handler `tokens_in_range`), **delta encore à faire** (`result_id: None`). Restent **B7** (cancelRequest) et **B8** (completionItem/resolve, `resolve_provider: Some(false)`).
> - **Stream C** : `referenceable_function_id`, `stable_id`, `SemanticErrorData`, `AnalyzeOptions::for_lsp` → **FAITS**. Reste **`KEYWORDS`/`is_identifier`** (= A3).
> - **Stream D** (doc-comments → hover) : **PENDING** — aucun champ `doc` sur les décls AST/HIR utilisateur ; `hover.rs` ne rend que la doc stdlib (métadonnée pré-existante).
> - **Reliquat actif** : A2, A3 (=C `KEYWORDS`), B1-delta, B7, B8, Stream D, Stream E.
>
> Les items barrés `~~ainsi~~` ci-dessous sont conservés pour traçabilité mais **faits**.

## État réel vs plan initial — l'ancien plan est ~70 % obsolète

Vérification ligne-à-ligne de `crates/axle_lsp/src/` + crates amont. **Ce qui
était listé « à faire » et qui est DÉJÀ FAIT** (donc retiré du plan) :

- **Réorg (Stream 1)** : `completion.rs` est déjà éclaté en `completion/`
  (`scope/members/import/context/type_ref/mod`). `folding.rs`, `selection.rs`,
  `type_nav.rs`, `highlight.rs`, `doc_comments.rs`, `render.rs` existent.
  **Tous les fichiers ≤ 450 lignes prod** (`completion/scope.rs` = 446 prod +
  tests ; `check_file_lengths.sh` vert). → L'arborescence profonde
  `server/session/cache/conversion/indexing/providers/handlers` du plan initial
  est désormais du **sur-engineering** : abandonnée.
- **Concurrence (Stream 2)** : `dispatch.rs` implémente déjà **debounce 150 ms**
  (`DEBOUNCE_MS`, `Settle::Debounced`), **`spawn_blocking`**, **drop si version
  périmée** (generation counter + `if d.version != version { return }`), et
  **`last_good_analysis`** préservé (`document.rs`). Guard DashMap tenu pendant le
  handler mais **panic-safe** par `catch_unwind` (design assumé, non-bug).
- **UTF-16 positions (Stream 3)** : `conversions.rs` utilise
  `column_utf16_to_bytes`. Les handlers de position sont corrects.
- **Bugs (Stream 5)** : UTF-16 entrée, `rename` word-at-cursor (`word_at_offset`,
  plus un stub), `signature_help` (compte les virgules profondeur-0 depuis le
  curseur), `stdlib.rs` no-panic (`get_or_init` → fallback `empty()`),
  `"::__"` → `axle_hir::naming::is_synthetic_function` partout, `hover` →
  `render_type` → `pretty_type`, `goto/document_symbols/workspace_symbols` →
  `hir.type_def_span(id)` réel. **Tous corrigés.**
- **Features (Stream 6)** : `typeDefinition`, `implementation`,
  `documentHighlight` (Read), `foldingRange`, `selectionRange` — **livrés**.
- **Doc** : `lsp-roadmap.md` est à jour (pas de « mensonge debounce » à corriger).

**Correction au plan initial** : `PipelineConfig` **n'existe pas** dans le code
(zéro occurrence source). `analysis.rs` utilise
`AnalyzeOptions::…with_inline_trivial(false).with_require_main(false)`.

**Périmètre retenu (réponses utilisateur)** : *correctness + SSOT + features prod
+ doc-comments→hover*. **Hors périmètre** : index pré-construits perf
(`ReferenceIndex/SymbolIndex/TokenIndex`) → reste Phase 5 (salsa) dans
`lsp-roadmap.md`.

**Branche** : créer `consolidation/lsp` depuis `main` (la courante,
`refactor/sema-stamp-reliquat`, est hors sujet).

---

## Contraintes CONVENTIONS (rappel, à tenir partout)

- No-panic (CONV-021/023), `Span` réel (CONV-024), ≤450 l/fichier (CONV-017).
- SSOT : `pretty_type` (CONV-009), `naming::*`, `abi::*`, pas de littéral dupliqué.
- Docs même commit (CONV-035). Samples + invariants verts (CONV-034).
- R-06 : zéro dépendance `axle_codegen` (déjà respecté).
- `cargo fmt --check`, `clippy -D warnings`, `for s in tools/check_*.sh; do bash $s; done` verts.

---

## Stream A — Correctness restant (bugs réels) + SSOT

### ~~A1. Bug colonnes UTF-16 dans les semantic tokens~~ — ✅ FAIT
`semantic_tokens.rs` utilise désormais `source_map.span_to_lsp_range(t.span)`
(UTF-16-correct). Plus de dépendance à `locate(...).column`.

### A2. `inlay_hints` ancrage fragile `find('=')` *(correctness, P1)* — **À FAIRE**
`inlay_hints.rs:98` localise le `=` via `snippet.find('=')`, qui peut tomber sur
un `=` dans une string/char avant le vrai `=` d'affectation.
- **Fix** : ancrer le hint sur la **fin du span de l'identifiant lié** (le binding
  du `let`/`const`) au lieu d'un scan textuel. Si le span de l'identifiant n'est
  pas disponible sur le `HirStmt` courant, scanner en sautant
  strings/chars/commentaires (réutiliser la logique de skip de
  `signature_help::active_param_index`). Garder le `unwrap_or(u32::MAX)` (sentinelle sûre).

### A3. SSOT mots-clés / identifiants → `axle_lexer` *(SSOT, P1)* — **À FAIRE** (= enabler C)
- `axle_lexer/src/token.rs` : ajouter `pub const KEYWORDS: &[&str]` (SSOT, liste
  alignée sur les `#[token(...)]` logos + le module `kw`) et
  `pub fn is_identifier(s: &str) -> bool` (1ʳᵉ lettre ident-start, reste
  ident-continue).
- Côté LSP : `completion/*` consomme `KEYWORDS` (retirer toute liste locale) ;
  `rename.rs` consomme `is_identifier` (retirer `is_valid_identifier` local s'il
  duplique).

### ~~A4. Code des diagnostics : `stable_id()` au lieu de `{:?}`~~ — ✅ FAIT
`ErrorCode::stable_id`/`from_stable_id` existent (`error/code.rs:206-219`) ;
`diagnostics.rs:121` et `code_actions.rs:176` les consomment.

### ~~A5. Code actions sur données structurées~~ — ✅ FAIT
`SemanticErrorData { None, UndefinedName{…}, StdlibTypeNeedsUse{…} }` + champ
`data` sur `SemanticError` (`error/diag.rs:33-62`) ; `code_actions.rs:158-161`
désérialise avec fallback message.

---

## Stream B — Features prod manquantes (capabilities)

Chaque feature = handler + méthode `tower_lsp::LanguageServer` dans `server.rs` +
enregistrement dans `capabilities.rs`.

### B1. `semanticTokens` range + delta *(P0)* — **range FAIT, delta À FAIRE**
- ✅ Range livré : `capabilities.rs:70` `range: Some(true)` + handler
  `tokens_in_range` (`semantic_tokens.rs:92`) + `server.rs:257`.
- **Reste le delta** (`SemanticTokensFullOptions { delta: Some(true) }`) si on émet
  un `result_id` (aujourd'hui `result_id: None`) : émettre un `result_id` monotone
  + cache du dernier `Vec<SemanticToken>` par URI ; sinon laisser `None`.

### ~~B2. `documentHighlight` — Read/Write~~ — ✅ FAIT (`highlight.rs:54`, WRITE sur déclarations/bindings).
### ~~B3. `callHierarchy`~~ — ✅ FAIT (`call_hierarchy.rs`, 3 méthodes `server.rs:197-216`).
### ~~B4. `declaration`~~ — ✅ FAIT (`requests.rs:38-54`, aliasé sur `goto::definition_at`).
### ~~B5. `didChangeWatchedFiles` + crawl boot~~ — ✅ FAIT (`server.rs:70-104` + `153-161`).
### ~~B6. Pull diagnostics `textDocument/diagnostic`~~ — ✅ FAIT (`requests.rs:281-302`, capability `capabilities.rs:78-83`).

### B7. `$/cancelRequest` *(P2)* — **À FAIRE**
Brancher l'annulation : table `request_id → CancellationToken` ; vérifier le token
aux points de découpe des handlers longs (ou laisser `spawn_blocking` se terminer
et jeter le résultat). A minima : accepter la notif sans erreur protocolaire.

### B8. `completionItem/resolve` *(P2, polish)* — **À FAIRE** (`resolve_provider: Some(false)`)
Peupler `detail`/`documentation` paresseusement à la résolution pour alléger la
payload de complétion (dépend de Stream D doc-comments pour la doc).

---

## Stream C — Enablers cross-crate (uniquement ceux requis ci-dessus)

À lander **avant** les streams qui les consomment. **Le seul enabler restant est
`KEYWORDS`/`is_identifier`** ; les autres sont livrés.

- ~~`axle_hir/src/expr/call_target.rs` : `referenceable_function_id`~~ — ✅ FAIT (`call_target.rs:53`).
- ~~`axle_sema/src/error/code.rs` : `stable_id` / `from_stable_id`~~ — ✅ FAIT.
- ~~`axle_sema/src/error/diag.rs` : `SemanticErrorData` + champ `data`~~ — ✅ FAIT.
- `axle_lexer/src/token.rs` : `KEYWORDS`, `is_identifier` — **À FAIRE** (requis par A3).
- ~~`axle_sema` : `AnalyzeOptions::for_lsp(...)`~~ — ✅ FAIT (`hir_builder/mod.rs:199-203`,
  pose `with_inline_trivial(false).with_require_main(false)`).

*Déjà présents, rien à faire* : `column_utf16_to_bytes` (pub), `resolve_method`,
`type_def_span`, `naming::{is_synthetic_function,is_internal,CTOR/DTOR_SUFFIX}`,
`pretty_type` (pub), `HirTypeDef::span`, `HirCallExpr::callee_span`.

---

## Stream D — Doc-comments → HIR → hover

`Token::DocComment` (lexer) et `axle_parser/.../doc_scan.rs` existent déjà, mais la
doc n'est **pas propagée** au HIR (aucun champ `doc`). Hover n'affiche rien.

1. **AST** : champ `doc: Option<String>` sur les décls (`FunctionDecl`,
   `field`/`ClassMember`, `TypeDecl`/struct/enum/interface). Le parser attache le
   `DocComment` précédant la déclaration (le scan existe).
2. **HIR** : champ `doc: Option<String>` sur `HirFunction` / `HirField` /
   `HirTypeDef` (toutes variantes). **CONV-026** : le défaut `None` doit passer par
   `..Default::default()` (ajouter `doc` aux `Default`), sinon
   `check_no_handwritten_hir_function_literal.sh` casse. **Stdlib metadata
   (CONV-cross-cut)** : `#[serde(default)]` sur le nouveau champ sérialisé sinon
   `stdlib_meta.bin` casse → rebuild `axle_stdlib` **et** `axle_cli`.
3. **Sema** : propager `ast.doc → hir.doc` dans le lowering des décls.
4. **Hover** : `hover.rs` ajoute le `doc` (markdown) sous la signature rendue.
5. **B8** : `completionItem/resolve` peut alors servir la doc.

*Ordre* : livrer Stream D **en dernier** (touche 4 crates ; isolé du reste).

---

## Stream E — Tests, docs, watchdogs

- **Tests** (`crates/axle_lsp/tests/`, noms `test_<unit>_<scenario>_<expected>`) :
  - `semantic_tokens_utf16.rs` : ligne avec `// café` → colonnes/longueurs UTF-16
    justes (régression A1).
  - `inlay_hints_anchor.rs` : `let s = "a=b"` → hint ancré au bon endroit (A2).
  - `code_actions_structured.rs` : E0002 via `diag.data` (A5) + fallback message.
  - `call_hierarchy.rs`, `document_highlight_write.rs`, `semantic_tokens_range.rs`,
    `pull_diagnostics.rs` (features B).
  - `doc_comment_hover.rs` (Stream D).
  - `no_panics.rs` : grep `unwrap/expect/panic` hors tests = 0 (garde CONV-021/023).
- **Docs (même commit, CONV-035)** :
  - `.claude/docs/lsp/` : maj capability matrix (nouvelles features),
    note UTF-16 sur les semantic tokens.
  - `.claude/docs/errors/*` : `SemanticErrorData` + `stable_id` (codage wire).
  - `.claude/docs/sema/pipeline/*` : `AnalyzeOptions::for_lsp`.
  - `.claude/roadmap/lsp-roadmap.md` : cocher ce qui est livré (call hierarchy,
    semantic tokens range/UTF-16 colonne, didChangeWatchedFiles, pull diags),
    laisser Phase 5 salsa + index perf.
- **Watchdogs** : `for s in tools/check_*.sh; do bash "$s"; done` verts
  (file_lengths, no_panic_family, no_dummy_span, no_inline_*, layers).

---

## Ordre de build (chaque palier compile + teste avant le suivant)

1. **C** (enablers : `referenceable_function_id`, `stable_id`, `SemanticErrorData`,
   `KEYWORDS`/`is_identifier`, `for_lsp`) → `cargo build --workspace`.
2. **A** (correctness + SSOT : A1 UTF-16 tokens, A2 inlay, A3 kw, A4 code, A5 data).
3. **B** (features : B1 range → B2 highlight → B3 callHierarchy → B4 declaration →
   B5 watched files → B6 pull diags → B7 cancel → B8 resolve).
4. **D** (doc-comments AST→HIR→sema→hover ; rebuild stdlib + cli).
5. **E** (tests + docs + watchdogs).

Palier = `cargo build -p axle_lsp` + `cargo test --workspace` verts.

## Vérification end-to-end

```bash
cargo build --workspace && cargo test --workspace
cargo clippy --workspace -- -D warnings && cargo fmt --check
for s in tools/check_*.sh; do bash "$s" || echo "FAIL $s"; done
# Manuel (éditeur LSP) :
#  - fichier avec `// café` puis un identifiant → semantic token coloré au bon offset (A1)
#  - `let s = "a=b"` → inlay type ancré correctement (A2)
#  - call hierarchy sur une fonction → incoming/outgoing justes (B3)
#  - écriture `x = 1` vs lecture `print(x)` → highlight Write vs Read (B2)
#  - fonction documentée `/// ...` → hover affiche la doc (Stream D)
```
