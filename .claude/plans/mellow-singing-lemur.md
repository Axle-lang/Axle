# Plan FINAL — Consolidation `axle_lsp` (révisé après audit du code réel, 2026-06-13)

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

### A1. Bug colonnes UTF-16 dans les semantic tokens *(correctness, P0)*
`semantic_tokens.rs::encode_tokens` (l. 211-238) calcule
`character`/`length` à partir de `source_map.locate(...).column`, qui est une
**colonne en octets**. Un caractère multi-octets avant un token le décale, et
`length` (octets) est faux pour le client (LSP attend des unités UTF-16).
- **Fix** : remplacer le couple `locate(start)`/`locate(end)` + arithmétique de
  colonnes par **`report.source_map.span_to_lsp_range(t.span)`** (déjà
  UTF-16-correct, utilisé par `diagnostics.rs::range_of`). En tirer
  `(line, character, length=end.character-start.character)` ; conserver le rejet
  des tokens multi-lignes, le `dedup`, et la delta-compression.
- Supprime la dépendance directe à `locate`/`source_id` dans `encode_tokens`.

### A2. `inlay_hints` ancrage fragile `find('=')` *(correctness, P1)*
`inlay_hints.rs:98` localise le `=` via `snippet.find('=')`, qui peut tomber sur
un `=` dans une string/char avant le vrai `=` d'affectation.
- **Fix** : ancrer le hint sur la **fin du span de l'identifiant lié** (le binding
  du `let`/`const`) au lieu d'un scan textuel. Si le span de l'identifiant n'est
  pas disponible sur le `HirStmt` courant, scanner en sautant
  strings/chars/commentaires (réutiliser la logique de skip de
  `signature_help::active_param_index`). Garder le `unwrap_or(u32::MAX)` (sentinelle sûre).

### A3. SSOT mots-clés / identifiants → `axle_lexer` *(SSOT, P1)*
- `axle_lexer/src/token.rs` : ajouter `pub const KEYWORDS: &[&str]` (SSOT, liste
  alignée sur les `#[token(...)]` logos + le module `kw`) et
  `pub fn is_identifier(s: &str) -> bool` (1ʳᵉ lettre ident-start, reste
  ident-continue).
- Côté LSP : `completion/*` consomme `KEYWORDS` (retirer toute liste locale) ;
  `rename.rs` consomme `is_identifier` (retirer `is_valid_identifier` local s'il
  duplique).

### A4. Code des diagnostics : `stable_id()` au lieu de `{:?}` *(SSOT, P1)*
`diagnostics.rs:121` encode le code via `format!("{:?}", e.code)`.
- `axle_sema/src/error/code.rs` : ajouter `ErrorCode::stable_id(&self) -> &'static str`
  et `from_stable_id(&str) -> Option<Self>` (table explicite E0001→…, source de
  vérité du codage wire).
- `diagnostics.rs` : `NumberOrString::String(e.code.stable_id().into())`.
- `code_actions.rs:159` : comparer via `stable_id()` au lieu de
  `ErrorCode::E0002.to_string()`.

### A5. Code actions sur données structurées plutôt que parsing du message *(robustesse, P1)*
`code_actions.rs::parse_undefined_name` (l. 176-194) reconstitue le nom fautif en
découpant le **texte** du message — fragile (casse à toute reformulation).
- `axle_sema/src/error/diag.rs` : ajouter `data: SemanticErrorData` à
  `SemanticError` (défaut `None`), avec
  `enum SemanticErrorData { None, UndefinedName { name: String, kind: NameKind }, StdlibTypeNeedsUse { name, module_path }, … }`
  (`Serialize/Deserialize` serde). **Remplir uniquement** les variantes utiles
  aux quick-fixes existants (E0002 / stdlib-use) dans les factories
  `error/msg/{name,…}.rs` — sans casser le pattern factory (CONV-008).
- `diagnostics.rs::semantic_to_diagnostic` : sérialiser `e.data` dans
  `Diagnostic.data` (JSON) quand ≠ `None`.
- `code_actions.rs` : si `diag.data` présent → l'utiliser ; sinon **fallback** sur
  `parse_undefined_name` (compat). Supprime le couplage au libellé.

---

## Stream B — Features prod manquantes (capabilities)

Chaque feature = handler + méthode `tower_lsp::LanguageServer` dans `server.rs` +
enregistrement dans `capabilities.rs`.

### B1. `semanticTokens` range + delta *(P0, suit A1)*
- `capabilities.rs:67` : `range: Some(true)` ; ajouter le support delta
  (`SemanticTokensFullOptions { delta: Some(true) }`) si on émet un `result_id`.
- Handler `semantic_tokens_range` : réutiliser `tokens()` puis filtrer les
  tuples dont la ligne tombe dans la range demandée (pas de nouveau walk).
- (Delta : optionnel — émettre `result_id` monotone + cache du dernier
  `Vec<SemanticToken>` par URI ; sinon laisser `None` et ne pas annoncer delta.)

### B2. `documentHighlight` — distinguer Read/Write *(P1)*
`highlight.rs` ne renvoie que Read. Marquer `DocumentHighlightKind::WRITE` sur les
occurrences en position d'écriture (LHS d'affectation / binding `let`/`const` /
`out`/`mut` param), Read sinon. Le `CursorClassifier`/`Collector` connaît déjà
les sites ; ajouter le drapeau write au moment de la collecte.

### B3. `callHierarchy` *(P1)*
`prepareCallHierarchy` + `incomingCalls` + `outgoingCalls`. S'appuyer sur le
`HirProgram` unité-projet : pour une fonction cible, *outgoing* = walk de son
corps collectant les `HirCallTarget::Function/Method` (via
`referenceable_function_id`, cf. C ci-dessous) ; *incoming* = walk de toutes les
fonctions cherchant les appels vers la cible. Capability + 3 méthodes serveur.

### B4. `declaration` *(P2, petit)*
`goto_declaration` : pour Axle (pas de séparation header/impl), aliaser sur la
même résolution que `definition` (`goto::definition_at`). Capability
`declaration_provider`.

### B5. `workspace/didChangeWatchedFiles` + crawl au boot *(P1)*
- `initialized` : crawl `walkdir` des `*.axle` sous `RootUri` → peupler
  `workspace_symbols` cross-fichiers même sur fichiers non ouverts.
- `did_change_watched_files` : invalider les caches/symbols des fichiers modifiés
  hors éditeur. Enregistrer la registration `didChangeWatchedFiles`.

### B6. Pull diagnostics `textDocument/diagnostic` *(P2)*
Méthode `diagnostic` : renvoyer `DocumentDiagnosticReport` calculé via
`diagnostics::collect_for_source` sur le snapshot courant (réutilise tout le
pipeline push existant). Capability `diagnostic_provider`.

### B7. `$/cancelRequest` *(P2)*
Brancher l'annulation : table `request_id → CancellationToken` ; vérifier le token
aux points de découpe des handlers longs (ou laisser `spawn_blocking` se terminer
et jeter le résultat). A minima : accepter la notif sans erreur protocolaire.

### B8. `completionItem/resolve` *(P2, polish)*
Peupler `detail`/`documentation` paresseusement à la résolution pour alléger la
payload de complétion (dépend de Stream C doc-comments pour la doc).

---

## Stream C — Enablers cross-crate (uniquement ceux requis ci-dessus)

À lander **avant** les streams qui les consomment. On ne crée que le strict
nécessaire (le reste de l'ancien Stream 0 est soit déjà présent, soit inutile au
périmètre).

- `axle_hir/src/expr/call_target.rs` :
  `HirCallTarget::referenceable_function_id(&self) -> Option<FunctionId>`
  (`Some` pour `Function`, `None` sinon) — requis par B3.
- `axle_sema/src/error/code.rs` : `stable_id` / `from_stable_id` — requis par A4.
- `axle_sema/src/error/diag.rs` : `SemanticErrorData` + champ `data` — requis par A5.
- `axle_lexer/src/token.rs` : `KEYWORDS`, `is_identifier` — requis par A3.
- `axle_sema` : **`AnalyzeOptions::for_lsp(...)`** public, sucre qui pose
  `with_inline_trivial(false).with_require_main(false)` (+ `ErrorsOnly`) en un
  point ; `analysis.rs` l'appelle (remplace les deux call-sites). *Cosmétique /
  SSOT — P2.* (NB : pas de `PipelineConfig`, il n'existe pas.)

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
