# Audit & plan de consolidation du crate `axle_lsp`

> **Statut de cette analyse**
> Lecture intégrale réalisée sur le crate `axle_lsp` (sources + tests) et sur les interfaces que ce crate consomme (`axle_diagnostics::source/span`, `axle_sema::lib + span_index + error`, `axle_hir::lib + program/expr top-levels`). Les zones non lues sont listées sous §0.2 et signalées en ligne par la mention **(non vérifié dans cette passe)** quand une affirmation en dépend. Les décisions structurelles ne dépendent pas de ces zones — elles sont contraintes par les APIs déjà observées.

---

## §0 Préambule — sources lues

### §0.1 Sources lues intégralement

**Crate `axle_lsp` (cible de l'audit) — 100 %**

| Fichier | LoC | Statut |
|---|---:|---|
| `Cargo.toml` | 30 | lu |
| `src/lib.rs` | 59 | lu |
| `src/server.rs` | 348 | lu |
| `src/document.rs` | 60 | lu |
| `src/analysis.rs` | 98 | lu |
| `src/conversions.rs` | 39 | lu |
| `src/diagnostics.rs` | 108 | lu |
| `src/hover.rs` | 205 | lu |
| `src/goto.rs` | 155 | lu |
| `src/completion.rs` | 196 | lu |
| `src/document_symbols.rs` | 225 | lu |
| `src/references.rs` | 199 | lu |
| `src/rename.rs` | 152 | lu |
| `src/code_actions.rs` | 183 | lu |
| `src/signature_help.rs` | 154 | lu |
| `src/inlay_hints.rs` | 121 | lu |
| `src/semantic_tokens.rs` | 165 | lu |
| `src/workspace_symbols.rs` | 137 | lu |
| `src/stdlib.rs` | 24 | lu |
| `src/logging.rs` | 24 | lu |
| `src/bin/axle-lsp.rs` | 21 | lu |
| `tests/handlers.rs` | 115 | lu |
| `tests/p1.rs` | 159 | lu |
| `tests/p2.rs` | 95 | lu |
| `tests/p2_extras.rs` | 133 | lu |
| `tests/smoke.rs` | 42 | lu |

**Crates en amont — interfaces consommées par le LSP**

| Fichier | Statut |
|---|---|
| `axle_diagnostics/src/lib.rs` | lu (façade publique) |
| `axle_diagnostics/src/source.rs` | lu intégralement (`SourceMap`, `SourceId`, `LspRange`, `LspPosition`, `Location`, `column_bytes_to_utf16`) |
| `axle_diagnostics/src/span.rs` | lu intégralement (variantes `Span::Source / Inherited / RuntimeSynth`, `SourceSpan`, `SyntheticReason`) |
| `axle_sema/src/lib.rs` | lu (façade publique, `analyze_with_opts`, `SemanticResult`) |
| `axle_sema/src/span_index.rs` | lu intégralement (`SpanIndex::build`, `smallest_enclosing`) |
| `axle_sema/src/error/{mod, code, diag}.rs` | lu intégralement (`ErrorCode`, `SemanticError`, macro `def_error!`) |
| `axle_sema/src/error/msg/name.rs` | lu (E0002 / E0003 / E0004 — formats des messages) |
| `axle_hir/src/lib.rs` | lu (façade publique, ré-exports) |
| `axle_hir/src/program/mod.rs` | lu jusqu'à `add_type` (`HirProgram`, invariants `functions/types`, `push_function`, `set_function`) |
| `axle_hir/src/expr/mod.rs` | lu (header + `HirExpr` struct, ré-exports), `HirExprKind` survolé via les usages dans `hover.rs` |

### §0.2 Sources **non** lues dans cette passe (à valider en seconde passe)

Le rapport reste actionnable sans ces sources, mais certaines décisions de détail méritent confirmation contre :

- `.claude/docs/` — **rien lu**. Toutes les références à *spec §xx* dans les commentaires du code (notamment `12-TOOLING-LSP.md`) reposent sur les citations du code lui-même.
- `.claude/roadmap/remaining.md` — **non lu**. Les priorités P0/P1/P2/P3 du §1.7 sont déduites de la cohérence interne du crate ; elles peuvent diverger de la roadmap officielle.
- `tests/samples/compile_pass`, `tests/samples/compile_fail` — **non lus**. Les cas pathologiques recensés au §3.3 viennent du code lu, pas des samples.
- `axle_common::abi` — **non lu**. Le §5 dérive la surface stdlib depuis `axle_hir::stdlib_metadata` + `axle_lsp::stdlib`.
- Reste de `axle_sema` : `hir_builder/` (LowerCtx, passes, transforms, checks/flow/ownership), `assignability`, `pretty/hir_dump`, l'API exacte de `AnalyzeOptions` — **survolés** via les noms de fichiers et les call-sites dans `axle_lsp::analysis`. L'API `analyze_with_opts(&program, opts) -> SemanticResult<HirProgram>` et `AnalyzeOptions::with_stdlib(&stdlib).with_inline_trivial(false)` sont confirmées par les call-sites.
- `axle_parser` (lib + erreurs) — **non lu**. La forme de `ParseError { span, message, hint }` est confirmée par `diagnostics::parse_to_diagnostic` ; pas d'info sur l'error recovery.
- `axle_ast` — **non lu**. Le LSP ne le consomme pas directement (passe par sema).
- `axle_hir::stdlib_metadata` — **non lu** au niveau fichier ; surface utilisée (`StdlibMetadata.modules`, `HirFunctionExport`, `HirTypeRef`) confirmée par `axle_lsp::completion`.
- `axle_hir::visitor` — **non lu** au niveau fichier ; le contrat (`HirVisit` avec `visit_expr/visit_stmt/visit_function/visit_block` + `walk_hir_*` defaults) est exhaustivement utilisé par 7 fichiers du LSP, donc bien compris.

Les recommandations P0/P1 ci-dessous ne supposent rien de plus que les APIs effectivement observées. Les recommandations P2/P3 reposant sur des hypothèses sur `.claude/docs/` sont étiquetées **[à confirmer doc]**.

---

## §1 Audit

### §1.1 État couche par couche

#### Couche 1 — Transport JSON-RPC

**Implémentation** : `tower-lsp` 0.x via `Server::new(stdin, stdout, socket)` dans `src/bin/axle-lsp.rs`. Runtime Tokio (`#[tokio::main]`). Tracing va sur stderr (`logging::init`), respectant la convention LSP "stdout réservé au protocole".

**Verdict** : correct, minimal, rien à corriger. Le binaire fait 21 LoC, c'est le bon niveau d'épaisseur. Note : `tower-lsp` est en mode maintenance — le crate `tower-lsp-server` (fork actif depuis 2024) le remplace de plus en plus. **[à confirmer doc]** — pas un blocker P0.

#### Couche 2 — Dispatcher (`server.rs`)

**Constat** : un seul `impl LanguageServer for AxleLanguageServer` dans `server.rs` (348 LoC) qui implémente 14 méthodes LSP. Chaque handler suit le même squelette :
1. extraction `uri` + `position` depuis params
2. délégation à `with_doc(&uri, fallback, |doc| feature::xxx(doc, ...))`
3. wrapping en `Ok(...)`

**Points positifs** :
- `catch_unwind` systématique via `with_doc` — un panic dans un handler ne tue pas le serveur. Bien.
- `#[instrument(skip_all)]` sur chaque handler → tracing automatique.
- Rename utilise un chemin séparé pour propager les `Error` structurés au client (pas de swallowing).

**Problèmes** :

1. **`server.rs` viole la règle des < 350 LoC.** Le dispatcher est un god-file. Chaque handler devrait être un appel d'une ligne à un module dédié `handlers/{hover,completion,...}.rs` qui prend `(&self, params)` et retourne le bon type LSP. Le dispatcher actuel mélange (a) extraction des params, (b) appel du provider, (c) emballage de la réponse.

2. **`reanalyze` reprend deux fois le lock sur `documents`** (lignes 53-68). Premier accès via `documents.get(&uri)` pour le texte → release. Deuxième via `documents.get_mut(&uri)` après l'analyse. Entre les deux, un autre `didChange` peut arriver et incrémenter la version. Quand on stocke le report, on écrase un état plus récent. C'est une **race**. La version dans `params.text_document.version` n'est jamais comparée à `d.version` avant l'écriture.

3. **`reanalyze` est synchrone dans une `async fn`** : `analyze_once(&text, &path)` est CPU-bound (lex + parse + sema) et tourne sur le thread de la task Tokio courante. Pour un fichier de 5 kLoC ça peut prendre des dizaines de ms ; pendant ce temps le worker tokio est bloqué pour TOUS les autres clients (en pratique il n'y en a qu'un, mais aussi pour le traitement d'autres requêtes du même client). Il faut `tokio::task::spawn_blocking` ou un thread pool dédié.

4. **`did_change` traite seulement le **dernier** content_change** (`params.content_changes.into_iter().next_back()`). Avec `TextDocumentSyncKind::FULL` c'est correct (un seul change full text). Avec `INCREMENTAL` (futur) ce serait un bug — il faut appliquer **toutes** les modifications dans l'ordre. Le commentaire ne prévient pas cette dépendance.

5. **Pas de debouncing.** Chaque keystroke déclenche `reanalyze`. À 80 wpm un utilisateur produit ~8 changes/seconde ; sur un fichier 5 kLoC à 30 ms l'analyse, ça sature un cœur. Il faut un debouncer ~200 ms par URI.

6. **Pas de cancellation.** Si un `didChange` arrive pendant qu'un `reanalyze` tourne, le travail en cours continue jusqu'au bout au lieu d'être abandonné. Tokio n'annule pas un `spawn_blocking` automatiquement.

7. **`semantic_tokens_full` ne retourne jamais `None`** (toujours `Ok(Some(SemanticTokensResult::Tokens(...)))`) même si `doc.report` est `None`. Le client recevra des tokens vides — pas un bug, mais incohérent avec les autres handlers qui retournent `None` dans cet état.

8. **Capabilities incomplètes** : pas de `documentHighlight`, `foldingRange`, `selectionRange`, `formatting`, `rangeFormatting`, `onTypeFormatting`, `callHierarchy`, `typeHierarchy`, `linkedEditingRange`. Voir §1.2.

#### Couche 3 — Session state (`document.rs` + `DashMap` dans `server.rs`)

**Modèle** :
- `DashMap<Url, Document>` partagé entre handlers.
- `Document { rope: Rope, version: i32, report: Option<AnalysisReport>, last_good_analysis: Option<Analysis> }`.

**Points positifs** :
- Le `Rope` (`ropey`) est le bon choix pour les édits incrémentaux (même si `TextDocumentSyncKind::FULL` rend le rope quasi-inutile aujourd'hui — la rope est jetée et reconstruite à chaque change).
- `last_good_analysis` : excellent pattern — permet aux features non-positionnelles (code actions, completion) de fonctionner pendant que l'utilisateur a une erreur de syntaxe. Bien conçu.

**Problèmes** :

1. **Le `last_good_analysis` est conservé mais ses spans pointent vers un texte **différent** de la rope actuelle.** Le commentaire de `replace_all` le reconnaît. Le risque : un handler qui mélange `last_good_analysis.hir` (vieux) avec `report.source_map` ou `doc.rope` (nouveau) — exactement ce que fait `code_actions::actions` qui fall-backs vers `last_good_analysis` mais utilise `params.text_document.uri` (= URI actuelle, OK) et `diag.range` (vient du client, basé sur les diagnostics envoyés → potentiellement obsolètes aussi → en pratique OK).
   - Plus subtil : si une feature ajoute plus tard `last_good_analysis` + `current_source_map`, les byte offsets seront silencieusement faux. Il faut **versionner** `last_good_analysis` avec le texte qui l'a produite (snapshot Arc<str> ou copie de la rope au moment du build).

2. **`DashMap` ne donne pas de cohérence transactionnelle.** Deux handlers `hover` + `goto_definition` lus en parallèle sur la même URI verront le même `Document` snapshot, mais un `didChange` entre les deux peut faire que goto pointe vers un état que hover n'a pas vu. Pas grave fonctionnellement (les deux retournent des positions cohérentes avec **un** état du document), mais ça mérite d'être documenté.

3. **Aucune éviction.** Documents jamais retirés du DashMap sauf `didClose`. Sur un workspace réel ce n'est pas un problème — clients envoient toujours `didClose` — mais en cas de bug client le DashMap grandit indéfiniment.

#### Couche 4 — Cache HIR (`AnalysisReport` dans `Document`)

**Constat** : il n'y a **pas vraiment de cache** au sens "Salsa-style memoization". `analyze_once` re-tourne tout (lex + parse + sema) à chaque `didOpen` et chaque `didChange`. Le "cache" se limite à conserver le résultat de la dernière analyse pour servir les requêtes read-only.

**Verdict** :
- Pour l'usage actuel (file 1-2 kLoC, single-file mode) c'est suffisant.
- **L'objectif "<50 ms hover/completion sur 5 kLoC"** : le hover/completion **lisent** le cache (`doc.report`) donc ils sont O(taille HIR) ms = quelques ms. Ils tiennent. Mais **l'analyse derrière `didChange`** qui rebuild le HIR est la latence visible utilisateur (le client envoie un didChange et n'aura ses nouveaux diagnostics qu'après reanalyze). Sur 5 kLoC le full pipeline lex+parse+sema est probablement 50-150 ms — au-dessus du budget. Solutions : (a) debouncing 200 ms, (b) spawn_blocking pour ne pas geler tokio, (c) à terme Salsa.

#### Couche 5 — Indexation symboles

**Constat** : aucun index pré-construit. Chaque handler refait un walk HIR :
- `hover` : un walk pour trouver le `HirExpr` par `HirNodeId` (linéaire dans le nombre d'expressions).
- `goto` : un walk pour trouver le `HirExpr` + un walk implicite via `walk_hir_program`.
- `references` : un walk complet à chaque requête.
- `signature_help` : un walk complet à chaque requête (en plus de la résolution par span_index).
- `semantic_tokens` : un walk complet, **rejoué intégralement** à chaque `semanticTokens/full`.

Le seul index existant est le `SpanIndex` de sema qui résout `(source, offset) → HirNodeId`. Bien, mais **utilisé pour résoudre le curseur**, pas pour servir les features.

**Problèmes** :
- `find_expr` (hover) et `find_expr_with_fn` (goto) sont deux variantes de la même opération `HirNodeId → HirExpr` : **doublon**.
- `references::Collector` et `signature_help::CallFinder` font chacun un walk complet : **doublon de walk**.
- Toute la résolution part de `HirNodeId` et redescend en walkant. Une `HashMap<HirNodeId, &HirExpr>` construite après chaque analyse (cf. `SpanIndex`) éliminerait tous ces walks.

### §1.2 Features LSP — état détaillé

Pour chaque feature : **présente / partielle / absente**, problèmes, et verdict.

| Feature LSP | État | Verdict |
|---|---|---|
| `initialize` / `initialized` / `shutdown` | présente | OK |
| `textDocument/didOpen` | présente | OK |
| `textDocument/didChange` (FULL sync) | présente | OK pour FULL, pas prêt pour INCREMENTAL |
| `textDocument/didClose` | présente | OK |
| `textDocument/didSave` | **absente** | bénin, l'analyse vient déjà du didChange |
| `textDocument/willSave[WaitUntil]` | absente | non requis sans formatter |
| `textDocument/publishDiagnostics` | présente | **drift potentiel — voir §1.3** |
| `textDocument/hover` | partielle | manque doc-comments, signatures, exemples |
| `textDocument/definition` | partielle | locals/params/fonctions/fields/types/scoped : OK. Mais imports, lambda captures, méthodes via interface : non traités. Spans des types reposent sur "première méthode" / "premier field" — heuristique foireuse. |
| `textDocument/typeDefinition` | **absente** | utile pour OO |
| `textDocument/declaration` | absente | redondant avec definition |
| `textDocument/implementation` | **absente** | important pour interfaces |
| `textDocument/references` | partielle | locals/params/fonctions : OK. Méthodes, fields, types non supportés. Pas cross-file. |
| `textDocument/documentHighlight` | **absente** | feature courante |
| `textDocument/documentSymbol` | présente | classes/structs/enums/interfaces/fns. Alias jamais affiché. Spans approximés à "premier child". |
| `workspace/symbol` | présente, basique | substring lowercase, pas fuzzy ranking, plafonnée à 200, **scope limité aux fichiers ouverts** |
| `textDocument/completion` | **partielle qui ment** | retourne TOUT (keywords + stdlib + symboles user) sans filtrage contextuel. Voir §1.3 |
| `completionItem/resolve` | absente | OK pour P0, utile pour docs lazy |
| `textDocument/signatureHelp` | **bug — voir §1.3** | active_param toujours faux |
| `textDocument/codeAction` | partielle | un seul code (E0002) géré, par parsing de message → fragile |
| `codeAction/resolve` | absente | OK |
| `textDocument/codeLens` / `codeLens/resolve` | absente | optionnel |
| `textDocument/documentLink` | absente | utile pour `use` paths |
| `textDocument/formatting` / `rangeFormatting` / `onTypeFormatting` | **absente** | nécessite un formatter séparé |
| `textDocument/rename` | partielle | locals/params/fonctions OK. **Méthodes/fields/types refusés**. Cross-file impossible. Pas de cross-document. |
| `textDocument/prepareRename` | **cassée** | `identifier_at_node` retourne toujours `None` → prepareRename retourne toujours `None` → l'éditeur ne propose pas de rename. **Bug latent** : tests passent uniquement le cas négatif (`None on nothing`). Pour un cas positif jamais testé, c'est mort. |
| `textDocument/inlayHint` | partielle | seulement `let`/`const` annotés. Pas de hint sur paramètres dans call sites, ni sur lambdas, ni sur return types implicites. |
| `inlayHint/resolve` | absente | OK |
| `textDocument/semanticTokens/full` | présente | OK structurellement |
| `textDocument/semanticTokens/full/delta` | **absente** | déclarée `Some(SemanticTokensFullOptions::Bool(true))` donc pas en mode `Delta` — OK |
| `textDocument/semanticTokens/range` | **absente** | range = false dans capabilities |
| `textDocument/foldingRange` | **absente** | utile |
| `textDocument/selectionRange` | **absente** | utile pour expand selection |
| `textDocument/callHierarchy/{prepare,incomingCalls,outgoingCalls}` | **absente** | important pour navigation |
| `textDocument/typeHierarchy/{prepare,subtypes,supertypes}` | **absente** | important pour interfaces |
| `textDocument/linkedEditingRange` | absente | rename live (rust-analyzer) |
| `textDocument/moniker` | absente | hors scope MVP |
| `textDocument/inlineValue` | absente | scope debugger |
| `textDocument/diagnostic` (pull model, LSP 3.17) | **absente** | optionnel mais moderne |
| `workspace/configuration` | absente | utile pour settings (.toml) |
| `workspace/didChangeConfiguration` | absente | idem |
| `workspace/didChangeWatchedFiles` | absente | utile pour invalider sur édit externe |
| `workspace/willCreateFiles` etc. | absente | scope multi-file futur |
| `workspace/diagnostic` | absente | LSP 3.17 |
| `workspace/applyEdit` | non requis (côté serveur)| OK |
| `workspace/executeCommand` | absente | utilisable pour custom actions |
| `window/showMessage[Request]` | présente via `client.log_message` | suffisant |
| `window/workDoneProgress/{create,cancel}` | absente | utile pour analyses longues |
| `$/progress` | absente | idem |
| `$/cancelRequest` | non géré explicitement | tower-lsp le gère partiellement |

**Verdict synthétique** : surface ~ MVP correct, mais **9 features critiques manquent** pour un usage prod : typeDefinition, implementation, documentHighlight, foldingRange, selectionRange, callHierarchy, typeHierarchy, formatting, et la completion contextuelle.

### §1.3 Bugs latents (par sévérité)

#### Sev 1 — bug qui rend la feature inutilisable

**B-01 (`rename.rs:98-110`) — `prepareRename` retourne toujours `None`.**
`identifier_at_node` est une fonction stub qui ne fait rien. Tous les paramètres préfixés `_`. Conséquence : `PrepareRenameResponse::RangeWithPlaceholder` n'est jamais retourné, donc l'éditeur considère qu'aucun symbole n'est renommable. Le test `prepare_rename_none_on_nothing_under_cursor` valide seulement le **cas négatif** — le cas positif est jamais testé.

**Fix** : reconstruire l'identifiant en slicant la rope entre les bordures de mot autour de l'offset. La position de l'identifiant ne vient pas du HIR (qui n'a pas le texte) mais de la rope. Helper à écrire : `fn word_at(rope: &Rope, offset: u32) -> Option<(u32, u32, String)>`.

**B-02 (`signature_help.rs:115-122`) — `active_param_index` ignore le curseur.**
Toujours retourne `call.args.len().saturating_sub(1)`. Le commentaire l'admet : *"No byte-level tracking of commas post-parse"*. Mais la rope est dispo : il suffit de compter les virgules entre `(` ouvrant et l'offset du curseur (en respectant la profondeur de parenthèses).

**Fix** : sliver `rope[call_paren_open..cursor]` et compter les `,` en niveau 0 de parens.

**B-03 (`conversions.rs:22-30`) — `position_to_offset` traite `character` comme byte offset.**
LSP 3.17 définit `character` en UTF-16 code units par défaut. Le code admet le bug en commentaire. **Asymétrie** avec `axle_diagnostics::SourceMap::span_to_lsp_range` qui produit du **UTF-16 correct** via `column_bytes_to_utf16`. Conséquence : sur un fichier ASCII pur ça marche, mais dès qu'on a `// ça marche` au-dessus du curseur sur la même ligne, **toutes les positions cliquées au-delà sont fausses** (en plus d'un byte par caractère 2-byte UTF-8).

**Fix** : symétrique de `column_bytes_to_utf16`. À écrire dans `axle_diagnostics::source` (pas dans le LSP) car c'est domain logic.

```rust
// dans axle_diagnostics::source
pub fn column_utf16_to_bytes(line_text: &str, utf16_col: u32) -> u32 { ... }
```

Et `axle_lsp::conversions::position_to_offset` appelle ce helper.

#### Sev 2 — bug qui fait mentir la feature

**B-04 (`code_actions.rs:83-94`) — parsing du message d'erreur pour récupérer le nom.**
```rust
message.split_once("Undefined variable:")
```
Mais le code `E0002` est utilisé par **5 factories différentes** dans `error/msg/name.rs` :
- `Undefined variable: {name}`
- `Undefined function: {name}`
- `Identifier `{name}` is reserved...`
- ``{name}` is not in scope`
- formats variés.

Le code action ne déclenche que sur le premier. C'est un drift garanti dès que la wording change. **Solution structurelle** : sema doit exposer des données structurées dans `SemanticError`, soit via un champ `subject: Option<String>` (le nom de l'identifiant offensant), soit via une API `SemanticError::quickfix_subject(&self) -> Option<QuickFixSubject>`. Voir §5.

**B-05 (`diagnostics.rs:75` + `code_actions.rs:74`) — encodage du code via `format!("{:?}", code)`.**
Le code passe par le `Debug` dérivé de `ErrorCode`. Si quelqu'un change le `Debug` (par exemple en ajoutant un `#[derive(Debug, Display)]` plus joli), les deux sites cassent silencieusement. **Encodage stable manquant**.

**Fix** : `ErrorCode::stable_id(&self) -> &'static str` qui retourne `"E0002"` etc. À ajouter dans `axle_sema::error::code` (un seul matchpoint).

**B-06 (`completion.rs:64-112`) — completion non contextuelle.**
La doc en haut du fichier le reconnaît : *"Baseline: merge three fixed sources into a single list, regardless of cursor context"*. Concrètement, après `foo.|` on devrait offrir les **méthodes/fields de foo**, pas tous les keywords et toute la stdlib. Idem après `Class::|`. Idem dans un import path. La completion actuelle pollue l'éditeur et fait passer le LSP pour un autocomplete brain-dead.

**Fix** : voir §3 (call tree par handler). En résumé : on regarde le caractère avant le curseur dans la rope ; selon `.` ou `::` ou rien, on rentre dans un mode différent ; le mode `.` requiert le **type de l'expression à gauche** (resolved via SpanIndex + HirExpr.ty + lookup type membres dans HIR).

**B-07 (`signature_help.rs:99-110`) — résolution méthode dépend de `method.0 as usize`.**
Ligne 108 : `let fid = methods.get(method.0 as usize).copied()?` — le commentaire dit *"same shape codegen uses in resolve_method"*. C'est correct uniquement si l'invariant *"l'index de la méthode dans la classe correspond au MethodId.0"* est maintenu par sema. **Pas documenté côté sema dans les fichiers lus**. Si demain l'ordre change, BUG-LSP-02 (mentionné dans le test) revient. C'est un **invariant non écrit**.

**Fix** : exposer un helper `axle_hir::HirProgram::resolve_method(class: TypeId, method: MethodId) -> Option<&HirFunction>` côté HIR pour cimenter l'invariant en un seul site.

**B-08 (`document_symbols.rs:99-115`) — span d'un struct = span de son premier field.**
Si une struct n'a pas de field (`struct Empty {}`), elle disparaît du outline (`fields.first()?` retourne None). Idem class sans méthode ni field — disparaît. Idem alias toujours filtré (`Alias { .. } => None`).

**Fix** : `HirTypeDef` doit porter son propre `span` (la position de la déclaration `class Foo`, `struct Bar`). À ajouter dans `axle_hir::program::type_def` (changement HIR breaking, mais nécessaire — affecte aussi `workspace_symbols` et `goto`).

**B-09 (`goto.rs:85-100`) — `type_span` lit le span du premier child.**
Même symptôme que B-08. `class Foo { /* vide */ }` n'a aucune destination de goto. Memberless types invisibles.

#### Sev 3 — bug bénin

**B-10 (`stdlib.rs:19`) — `expect(...)` sur deserialization.**
Si jamais le binaire est corrompu (build cassé, partial copy), le **premier** appel à `stdlib()` panic. Tout le serveur crash. `with_doc` ne capture pas ça car `stdlib()` est appelé depuis `analyze_once` qui s'exécute dans `reanalyze` — pas wrappé en `catch_unwind`.

**Fix** : `stdlib() -> Option<&'static StdlibMetadata>` + au boot, si `None`, envoyer `showMessage(Error, ...)` au client et continuer avec une stdlib vide (les diagnostics seront moins bons mais le serveur reste vivant).

**B-11 (`tests/handlers.rs:24`) — `URI.parse().unwrap()`.**
Code de test uniquement. Pas un blocker mais ne respecte pas la règle "no unwrap hors tests" du brief de l'utilisateur. *Note* : la règle de Rayan dit "hors tests" donc OK ici.

**B-12 (`completion.rs:117-119`) — filtrage des synthétiques par `contains("::__")`.**
Magic string. Le naming convention `Class::__ctor`, `Class::__dtor` est implicite et dupliqué dans 4 fichiers (`completion.rs`, `code_actions.rs`, `rename.rs`, `workspace_symbols.rs`). Si demain on ajoute `Class::__copy_ctor`, il faut éditer 4 fichiers. **Constante manquante**.

**Fix** : `axle_hir::naming::is_synthetic_method(name: &str) -> bool` (le fichier `axle_hir::naming` existe déjà — vu dans `lib.rs`).

**B-13 (`semantic_tokens.rs:107`) — `StructInit` classé comme `T_TYPE`.**
`new Foo { a: 1 }` produit un token sur **toute** l'expression `new Foo { ... }` typé TYPE. C'est faux : seul `Foo` est un type. Le résultat : sur les éditeurs, toute la construction est colorée comme un nom de type, ce qui est confusant. Il faut une sous-extraction du span du `Foo`.

**B-14 (`inlay_hints.rs:86-89`) — `snippet.find('=')` peut matcher un `=` interne.**
Sur `let x = (a == b);` la string contient deux `=`. Le `find('=')` retourne le **premier** — la longueur de `(` est 0, donc le hint se met devant le `=` du `==`. Faux pour la position. En pratique l'ancre est avant le RHS, donc le premier `=` est presque toujours celui de l'assignation, mais ce n'est pas garanti (pattern match destructuring, default args…).

**Fix** : on n'a pas besoin de chercher dans la rope ; le `HirVariableDecl` doit exposer un `eq_span` ou bien on prend `decl.init.span.start() - 1` (rope.byte(pos-1) doit être `=`). Plus simple : poser le hint juste après le span de l'identifiant `x` (qui devrait être disponible dans `HirVariableDecl`). Mais **HirVariableDecl pas inspecté dans cette passe** ; à vérifier.

**B-15 (`hover.rs:128-189`) — `describe_kind` ne reflète pas les modes mémoire.**
`HeapAlloc(_) => "heap allocation (own)"` — OK pour le kind, mais le hover ne dit rien de **l'arena de destination**, **du refcount initial**, **du flag mut/borrow** si applicable. Pour un langage où la gestion mémoire est centrale, c'est un manque DX. Voir §1.6.

**B-16 (`workspace_symbols.rs:101-106`) — `matches` est case-insensitive substring, pas fuzzy.**
`"alph"` matche `alpha`, mais `"alh"` (typo) ne matche pas. VS Code et JetBrains attendent du fuzzy matching (Sublime/fzf style). Pas un blocker P0 mais UX faible.

**Fix** : un mini-fuzzy `score(query, haystack) -> Option<i32>` (algo type fzf simplifié, ~30 LoC).

**B-17 (`workspace_symbols.rs:31`) — `out.truncate(MAX_RESULTS)` ne sort pas trié par pertinence.**
Truncation arbitraire des 200 premiers sans ranking → on coupe peut-être les bons résultats. À combiner avec B-16.

**B-18 (`server.rs:60`) — `let version = self.documents.get(&uri).map(|d| d.version);` lit un version potentiellement obsolète.**
Le code récupère la version après l'analyse et l'envoie au client avec les diagnostics. Si entre l'analyse et la lecture de la version un autre `didChange` est arrivé, le client peut recevoir des diagnostics étiquetés avec une version **postérieure** au texte qu'ils décrivent → l'éditeur peut afficher les diagnostics aux mauvais endroits. **Race latente**.

**Fix** : snapshot `(text, version)` au début de `reanalyze` et n'écrire le report que si la version courante est ≥ celle snapshotée. Sinon : drop le résultat (un nouveau reanalyze est en route).

**B-19 (`document.rs:49-53`) — `replace_all` jette `report` mais garde `last_good_analysis`.**
Pattern OK, mais à terme s'il y a une nouvelle analyse partielle (parse OK, sema KO), on doit aussi mettre à jour `last_good_analysis` uniquement si la nouvelle est strictement meilleure (sema OK). Le code dans `reanalyze` :
```rust
if let Some(good) = new_good {
    d.last_good_analysis = Some(good);
}
```
écrase l'ancien `last_good_analysis` à chaque fois que sema passe. Bien. Mais si sema échoue, l'ancien reste, et **ses spans pointent vers un texte différent de la rope actuelle**. C'est le bug que mentionne le commentaire — déjà mentionné en §1.1. Le seul handler qui touche `last_good_analysis` est `code_actions`, qui ne consomme pas les spans du HIR. OK aujourd'hui, fragile demain.

#### Sev 4 — défaut architectural sans symptôme immédiat

**B-20 — `mut` parameter sur Document jamais inspecté à propos de version.**
Dans `did_change`, le code fait `d.replace_all(&change.text, version)` sans vérifier que `version > d.version`. Le client peut envoyer des changes hors-ordre (peu probable mais possible).

**B-21 — pas de support pour multi-file (use / import).**
`analyze_once` ne reçoit qu'un `path` et n'inclut pas les imports. Donc resolveurs cross-file ne marchent pas. C'est cohérent avec le scope "MVP single-file", mais à un moment ça doit s'ouvrir.

**B-22 — workspace state global manquant.**
Pas de `WorkspaceFolders`, pas de `RootUri`. `workspace_symbols::search` ne sait pas où sont les fichiers du projet — il ne voit que les fichiers ouverts.

**B-23 — `tracing` mais pas de niveau "ouvre/ferme" sur les handlers.**
`#[instrument]` est posé mais aucun log INFO/DEBUG explicite n'est émis. Pas de trace de durée des requêtes pour diagnostiquer les lenteurs.

**B-24 — pas de telemetry/metrics interne.**
Pas de compteur "requêtes par méthode", "errors per category", "p99 latency". Important pour un projet prod.

### §1.4 Violations de responsabilité — sema vs LSP

**V-01 (CRITIQUE) — `code_actions.rs` parse les messages d'erreur de sema.**
Voir B-04. C'est le LSP qui essaie de désérialiser un message formaté pour récupérer une information sémantique. **C'est sema qui doit l'exposer.** Cette violation est exactement ce que dit le brief : *"Toute logique sémantique vient de axle_sema, le LSP ne décide rien que sema pourrait décider."*

**V-02 — `code_actions.rs` re-implémente une recherche de symboles par nom.**
`suggest_replacements` itère `hir.functions`, `f.params`, `f.locals`. Cette logique "trouver les symboles visibles à un point de code" existe nécessairement dans sema (résolution de noms). Le LSP ne devrait pas connaître l'algorithme de visibilité — il devrait demander à sema *"quels symboles sont in-scope au span X ?"*.

**V-03 — `completion.rs` re-implémente partiellement la stdlib et la liste des keywords.**
Le tableau `KEYWORDS` est hardcodé dans `completion.rs`. C'est de la connaissance du langage qui doit venir du lexer ou d'un module commun (`axle_lexer::keywords()` p.ex.). Si demain on ajoute `defer`, il faut éditer le lexer ET le LSP.

**V-04 — `signature_help.rs` re-implémente la résolution de méthodes par index.**
Voir B-07. Le LSP refait `methods.get(method.0 as usize)` au lieu de demander à sema/HIR.

**V-05 — `hover.rs` re-implémente le pretty-printing des types.**
`hover::format_type` est une réimplémentation parallèle de ce que fait probablement `axle_sema::pretty::hir_dump`. Sema connaît déjà comment afficher un `HirType` (pour ses propres messages d'erreur). Drift garanti à long terme.

**Fix** : exposer `axle_hir::pretty::format_type(&HirType, &HirProgram) -> String` (ou similaire). Sema l'utilise pour ses erreurs, codegen pour ses logs, LSP pour son hover. **Une seule fonction.**

**V-06 — `goto.rs::type_span` invente un span à partir des children.**
Quand un type n'a pas de span propre, le LSP "fabrique" un span depuis le premier child. C'est une **décision sémantique** déguisée en heuristique LSP. La bonne forme : `HirTypeDef` porte un `span` et le LSP ne fait que le lire.

**V-07 — `completion.rs::describe_signature` re-formatte la signature stdlib.**
Le format `fn name(p: T) : R` est dupliqué dans `completion.rs::describe_signature`, `completion.rs::append_user_symbols` (sa version `HirFunction`), `document_symbols.rs::fn_signature`, `signature_help.rs::render`. **4 sites** qui doivent rester en sync.

**V-08 — `references.rs` connaît les variantes opaques de `HirCallTarget`.**
La liste *Builtin / Constructor / Lambda / Import* qu'il faut **ignorer** est dupliquée dans `goto.rs`, `references.rs`, `signature_help.rs`. Si demain on ajoute un nouveau variant `HirCallTarget::Trait(...)`, il faut éditer 3 sites du LSP qui peuvent l'oublier.

**Fix** : `HirCallTarget::referenceable_function_id() -> Option<FunctionId>` qui répond `Some(fid)` pour `Function`, `None` pour les autres. Méthode sur l'enum, ajoutée à `axle_hir`.

**V-09 — `rename.rs::is_valid_identifier` re-implémente les règles d'identifiants.**
ASCII alpha + alpha-numeric + `_`. Si demain Axle accepte des identifiants Unicode (cf. commentaire dans `conversions.rs` qui anticipe le UTF-16 caveat), il faut éditer ici. **Devrait vivre dans `axle_lexer`** (qui sait déjà parser les identifiants).

### §1.5 Doublons (re-implémentations partielles)

| Pattern dupliqué | Sites | Fix proposé |
|---|---|---|
| `find_expr` par `HirNodeId` | `hover.rs:44`, `goto.rs:112` | `axle_hir::indices::ExprIndex { by_node: HashMap<HirNodeId, &HirExpr> }` |
| walk_hir collectant tous les `Local`/`Param`/`Call` matches | `references.rs:117`, `signature_help.rs:39` | un visiteur générique paramétré par un predicate |
| Format signature de fonction | `completion.rs` x2, `document_symbols.rs`, `signature_help.rs` | `axle_hir::pretty::format_signature(&HirFunction, &HirProgram)` |
| Format type | `hover.rs`, `completion.rs::format_type_ref` | `axle_hir::pretty::format_type` |
| `to_tower_range` | présent dans `conversions.rs`, dupliqué dans `diagnostics.rs::lsp_range_to_tower` | garder le `conversions.rs` ; supprimer le `diagnostics.rs` |
| Détection synthétique par `name.contains("::__")` | `completion.rs`, `code_actions.rs`, `rename.rs`, `workspace_symbols.rs` | `axle_hir::naming::is_synthetic_function(name)` |
| Span de type via "premier child" | `goto.rs::type_span`, `document_symbols.rs::class_span`, `workspace_symbols.rs::first_span` | `HirTypeDef::span` champ direct |
| Filtrage `is_anonymous` puis skip | présent partout | helper `HirFunction::has_source_span(&self) -> bool` |
| Variantes opaques de `HirCallTarget` à ignorer | `goto.rs`, `references.rs`, `signature_help.rs` | helper `HirCallTarget::referenceable_function_id()` |
| Levenshtein | `code_actions.rs` | OK pour now (un seul site) |
| Liste keywords | `completion.rs::KEYWORDS` | re-exporter `axle_lexer::KEYWORDS` |
| `position_to_byte_offset` | `inlay_hints.rs:39`, `conversions.rs:22` (mais avec semantics différentes !) | unifier |

### §1.6 Naming et sémantique (incohérences)

| Constat | Recommandation |
|---|---|
| `position_to_offset` (LSP) renvoie `Option<u32>`. `position_to_byte_offset` (inlay_hints) renvoie `u32` (avec fallback à `rope.len_bytes()`). Deux comportements différents pour la même opération. | Une seule fonction. Le fallback "fin de la rope" est dangereux : peut faire matcher des choses qu'on ne devrait pas matcher. |
| `axle_lsp::conversions::to_tower_range` vs `axle_lsp::diagnostics::lsp_range_to_tower` — deux noms, même fonction | Garder `conversions::to_tower_range`. |
| `last_good_analysis` est conservé même quand replace_all jette `report` | Sémantique floue : "stale-but-useful". À documenter, ou renommer `stale_analysis_for_string_lookups_only`. |
| `analyze_once` est appelé à chaque `didChange` → le mot "once" est trompeur | Renommer `run_pipeline` ou `analyze_fresh`. |
| `Hover::format_type` est `pub` mais pas dans un module pretty | À déplacer dans `axle_hir::pretty::format_type` (cf. V-05). |
| `RefTarget` ne contient pas Method/Field — limite implicite | Renommer `LocatableRefTarget` ou enrichir avec Method/Field/Type. |
| `AnalysisReport.analysis` field vs `Analysis` type — nesting peu lisible | Inverser : `Analysis { hir, span_index, source_map, source_id, errors_by_stage }` + `Document::analysis: Option<Analysis>` (et plus de `report` qui contient une `analysis`). |
| Le champ `last_good_analysis: Option<Analysis>` co-existe avec `report.analysis: Option<Analysis>` — deux options imbriquées d'analyses | Renommer `cached_analysis` vs `current_analysis`. |
| `is_clean` méthode = pas d'erreurs ; mais `Analysis` peut être présent même quand lex/parse a échoué ? Non, vérifié : `Analysis` est `Some` ssi toutes les phases ont passé | OK, mais doc précise à ajouter. |

### §1.7 Synthèse priorisée

#### P0 — bloquant pour usage prod (à faire avant toute autre feature)

| Tâche | Bug | Effort estimé |
|---|---|---|
| Fixer `prepareRename` (B-01) | rename inutilisable depuis VS Code | 0.5 j |
| Fixer `active_param_index` (B-02) | signatureHelp ment | 0.5 j |
| Fixer UTF-16 dans `position_to_offset` (B-03) | toutes positions fausses sur i18n | 0.5 j |
| Exposer `ErrorCode::stable_id()` (B-05) + adapter LSP | encodage fragile | 0.5 j |
| Exposer données structurées dans `SemanticError` pour quickfix (B-04 / V-01) | drift sema↔LSP | 1 j |
| Race condition `reanalyze` (B-18, version drift) | diagnostics aux mauvais endroits | 0.5 j |
| `analyze_once` en `spawn_blocking` | tokio bloqué | 0.5 j |
| `stdlib()` ne plus panic (B-10) | crash possible | 0.25 j |
| Debouncing `didChange` (200 ms) | charge CPU | 0.5 j |
| Refactor `server.rs` → `handlers/` < 350 LoC chacun | god-file | 1 j |
| Constantes centralisées (méthodes JSON-RPC, codes erreur internes, magic strings) | maintenance | 0.5 j |

**Total P0 : ~6.25 j-dev**

#### P1 — features manquantes critiques pour usage quotidien

| Tâche | Effort |
|---|---|
| Completion contextuelle (`.`, `::`, mots-clés selon contexte) | 2 j |
| `textDocument/typeDefinition` + `implementation` | 1 j |
| `textDocument/documentHighlight` | 0.5 j |
| `textDocument/foldingRange` (basé sur HIR blocks) | 0.5 j |
| `textDocument/selectionRange` | 0.5 j |
| `HirTypeDef.span` (B-08 / B-09 / V-06) — changement breaking côté HIR | 1 j |
| `axle_hir::pretty::format_type` + `format_signature` (V-05 / V-07) | 0.5 j |
| `ExprIndex` (HashMap<HirNodeId, &HirExpr>) intégré au HIR ou au cache LSP | 0.5 j |
| Cancellation `$/cancelRequest` (annulation du spawn_blocking) | 0.5 j |
| Rename des méthodes, fields, types (avec checks de validité par sema) | 2 j |
| Hover : doc-comments (à parser dans le lexer / parser) | 1 j |

**Total P1 : ~10 j-dev**

#### P2 — qualité, performance, multi-file

| Tâche | Effort |
|---|---|
| `textDocument/callHierarchy/{prepare,incoming,outgoing}` | 1 j |
| `textDocument/typeHierarchy/{prepare,subtypes,supertypes}` | 1 j |
| Workspace symbols : indexer les fichiers non-ouverts (file crawler limité au RootUri) | 2 j |
| Cache HIR avec invalidation par hash de texte (avant Salsa) | 1 j |
| Inlay hints : paramètres, return types implicites, allocation site | 1 j |
| Semantic tokens : delta updates + range | 1 j |
| Code actions : ajouter d'autres codes (E0006 missing arg, E0014 undefined type, E0016 missing field) | 2 j |
| Formatting (formatter séparé, hors LSP) | hors scope |
| Pull-model diagnostics (LSP 3.17) | 0.5 j |
| Telemetry : compteurs par méthode, p99 latency | 0.5 j |

**Total P2 : ~10 j-dev**

#### P3 — polish, futur

- Salsa incremental layer.
- Multi-file resolveur de `use` / imports.
- VSCode extension dans `editors/vscode/`.
- JetBrains plugin (utilise le LSP via `intellij-lsp` SDK).
- Linked editing range.
- Code lenses (run/debug à côté de chaque fn).
- Inline values pour debugger DAP futur.

---

## §2 Architecture cible

### §2.1 Arborescence du crate `axle_lsp`

```
crates/axle_lsp/
├── Cargo.toml
├── README.md
└── src/
    ├── lib.rs                       # uniquement re-exports
    ├── bin/
    │   └── axle-lsp.rs              # entry point stdio, < 30 LoC
    ├── server/
    │   ├── mod.rs                   # AxleLanguageServer struct + Builder
    │   ├── dispatcher.rs            # impl LanguageServer (un appel par méthode, ≤ 5 lignes)
    │   ├── capabilities.rs          # build_capabilities() — ServerCapabilities centralisé
    │   ├── lifecycle.rs             # initialize / initialized / shutdown / cancel
    │   └── panic_guard.rs           # with_doc / catch_unwind helpers
    ├── session/
    │   ├── mod.rs
    │   ├── store.rs                 # DocumentStore (wrap DashMap, version-checked writes)
    │   ├── document.rs              # Document struct
    │   ├── snapshot.rs              # AnalysisSnapshot (immutable, partagé entre handlers)
    │   └── debouncer.rs             # per-URI debouncer (200 ms)
    ├── cache/
    │   ├── mod.rs
    │   ├── analysis_cache.rs        # versionned cache + invalidation policy
    │   └── workspace_index.rs       # workspace-wide symbol index (P2)
    ├── pipeline/
    │   ├── mod.rs
    │   └── analyze.rs               # spawn_blocking wrapper autour de sema
    ├── conversion/
    │   ├── mod.rs
    │   ├── position.rs              # UTF-16 ↔ byte offset, bidirectionnel
    │   ├── span.rs                  # Span ↔ tower_lsp::Range
    │   └── uri.rs                   # Url ↔ PathBuf
    ├── indexing/                    # construits depuis HIR après chaque analyse
    │   ├── mod.rs
    │   ├── expr_index.rs            # HashMap<HirNodeId, &HirExpr> + enclosing fn
    │   ├── reference_index.rs       # Def → Vec<Use>
    │   ├── symbol_index.rs          # per-doc + per-workspace
    │   └── token_index.rs           # tokens sémantiques pré-calculés
    ├── handlers/                    # un fichier par méthode LSP
    │   ├── mod.rs
    │   ├── did_open.rs
    │   ├── did_change.rs
    │   ├── did_close.rs
    │   ├── did_save.rs
    │   ├── document_diagnostic.rs   # pull model
    │   └── workspace_diagnostic.rs
    ├── providers/                   # logique des features, indépendante du transport
    │   ├── mod.rs
    │   ├── navigation/
    │   │   ├── mod.rs
    │   │   ├── definition.rs
    │   │   ├── type_definition.rs
    │   │   ├── implementation.rs
    │   │   ├── declaration.rs
    │   │   └── references.rs
    │   ├── hover/
    │   │   ├── mod.rs
    │   │   ├── render.rs            # markdown rendering
    │   │   └── doc_comments.rs      # P1 (doc comments)
    │   ├── completion/
    │   │   ├── mod.rs
    │   │   ├── context.rs           # détection (., ::, plain, in-string)
    │   │   ├── members.rs           # `obj.|`
    │   │   ├── scoped.rs            # `Class::|`
    │   │   ├── global.rs            # mot brut
    │   │   ├── keywords.rs          # ré-exporte axle_lexer::KEYWORDS
    │   │   └── snippets.rs          # for / if / fn templates
    │   ├── signature_help/
    │   │   ├── mod.rs
    │   │   ├── enclosing_call.rs
    │   │   └── active_param.rs
    │   ├── symbols/
    │   │   ├── mod.rs
    │   │   ├── document.rs
    │   │   └── workspace.rs
    │   ├── highlight/
    │   │   ├── mod.rs
    │   │   └── document_highlight.rs
    │   ├── inlay/
    │   │   ├── mod.rs
    │   │   ├── let_decl.rs
    │   │   ├── call_params.rs
    │   │   └── implicit_return.rs
    │   ├── semantic_tokens/
    │   │   ├── mod.rs
    │   │   ├── legend.rs            # const TOKEN_TYPES / TOKEN_MODIFIERS
    │   │   ├── builder.rs           # raw tokens from HIR
    │   │   └── encoder.rs           # delta encoding
    │   ├── folding/
    │   │   ├── mod.rs
    │   │   └── blocks.rs            # blocks, comments, regions
    │   ├── selection/
    │   │   ├── mod.rs
    │   │   └── ranges.rs            # smart expand selection
    │   ├── hierarchy/
    │   │   ├── mod.rs
    │   │   ├── call.rs              # call hierarchy
    │   │   └── type_.rs             # type hierarchy
    │   └── refactor/
    │       ├── mod.rs
    │       ├── rename.rs
    │       ├── prepare_rename.rs
    │       └── identifier.rs        # word_at_offset, validation
    ├── code_actions/
    │   ├── mod.rs
    │   ├── registry.rs              # code → Vec<dyn QuickFix> mapping
    │   ├── undefined_variable.rs    # E0002
    │   ├── wrong_argc.rs            # E0006 (P2)
    │   ├── undefined_type.rs        # E0014 (P2)
    │   └── similarity.rs            # Levenshtein helper, partagé
    ├── diagnostics/
    │   ├── mod.rs
    │   ├── publisher.rs             # cohérence version
    │   ├── render.rs                # Sema/Parse/Lex error → lsp_types::Diagnostic
    │   └── related.rs               # RelatedInformation pour erreurs multi-spans
    ├── stdlib_loader.rs             # lazy load de stdlib metadata (no panic)
    ├── logging.rs                   # tracing subscriber
    ├── errors.rs                    # InternalError enum (cf. §6.4)
    └── constants.rs                 # source name "axle", method names, magic strings
```

**Règles d'organisation**

1. **`lib.rs` ne contient que des `pub mod` et `pub use`.** Pas de logique, pas de constantes — juste un point d'entrée pour la doc et le linter.
2. **Chaque `mod.rs` < 100 LoC** (re-exports uniquement). Pas de god `mod.rs`.
3. **Chaque fichier non-`mod.rs` < 350 LoC.** Si on dépasse, on splitte par responsabilité (`builder.rs` + `encoder.rs` p.ex.).
4. **Aucune string hardcodée hors `constants.rs`.** Codes JSON-RPC, source name, magic patterns (`"::__"`), capabilities — tout vient de constantes nommées.
5. **`handlers/` consomme `providers/`.** Aucun handler ne fait de logique : il extrait les params, appelle le provider, emballe la réponse. Un handler ≤ 30 LoC.
6. **`providers/` consomme `indexing/` + `session/`.** Aucun provider ne touche au transport. Pas d'`async`, pas de `LspResult` — juste des fonctions pures `fn(...) -> Option<T>`.
7. **`indexing/` consomme `axle_hir` + `axle_sema`.** Reconstruit des index à partir du HIR. Pas de mutation, pas d'async.
8. **`session/` est la **seule** couche qui mute (le DocumentStore).** Tout le reste est read-only.
9. **`pipeline/` est la **seule** couche qui appelle sema.** `providers/` ne fait JAMAIS appel à sema directement — il lit le `Analysis` snapshot.

### §2.2 Schéma — flux d'une requête LSP

```
                            ┌────────────────────────────────────────┐
   stdin (JSON-RPC frames)  │                                        │
   ──────────────────────►  │         tower-lsp transport            │
                            │         (framing + parsing)            │
                            │                                        │
                            └──────────────────┬─────────────────────┘
                                               │  trait LanguageServer
                                               ▼
            ┌────────────────────────────────────────────────────────────┐
            │                  server::dispatcher                        │
            │     ─────────────────────────────────────────────────      │
            │     async fn hover(&self, params) -> LspResult<Hover> {    │
            │         let req = HoverReq::from(params);                  │
            │         self.panic_guard(|| handlers::hover(self, req))    │
            │     }                                                      │
            └─────────────────────────┬──────────────────────────────────┘
                                      │
                                      ▼
            ┌────────────────────────────────────────────────────────────┐
            │                  handlers::hover                           │
            │     ────────────────────────────                           │
            │     1. lookup session.snapshot(uri)                        │
            │     2. providers::hover::compute(&snapshot, position)      │
            │     3. wrap into Hover / Option<Hover>                     │
            └─────────────────────────┬──────────────────────────────────┘
                                      │
                                      ▼
            ┌────────────────────────────────────────────────────────────┐
            │             session::DocumentStore                         │
            │                                                            │
            │     get(uri) -> Option<Arc<AnalysisSnapshot>>              │
            │     (snapshot is immutable, can be held across awaits)     │
            └─────────────────────────┬──────────────────────────────────┘
                                      │
                                      ▼
            ┌────────────────────────────────────────────────────────────┐
            │             providers::hover::compute                      │
            │                                                            │
            │     1. position → offset (conversion::position::to_byte)   │
            │     2. offset → HirNodeId (snapshot.span_index)            │
            │     3. HirNodeId → &HirExpr (snapshot.expr_index)          │
            │     4. render (markdown)                                   │
            └─────────────────────────┬──────────────────────────────────┘
                                      │
                                      ▼
                             ┌────────────────────────┐
                             │  Arc<AnalysisSnapshot> │
                             │  ────────────────────  │
                             │  hir: HirProgram       │
                             │  span_index: SpanIndex │
                             │  expr_index: ExprIndex │
                             │  ref_index: RefIndex   │
                             │  source_map: SourceMap │
                             │  source_id: SourceId   │
                             │  text_version: i32     │
                             │  rope: Rope            │
                             └────────────────────────┘
                                      │
                                      ▼ build pipeline (cf §2.3)
                          ┌─────────────────────────────────────┐
                          │  pipeline::analyze                  │
                          │  ──────────────────                 │
                          │  spawn_blocking(move || {           │
                          │      tokenize → parse → sema        │
                          │  })                                 │
                          └─────────────────────────────────────┘
                                      │
                                      ▼
                              axle_sema (immutable)
                                      │
                                      ▼
                              axle_hir (immutable)
                                      │
                                      ▼
                              axle_diagnostics
```

### §2.3 Cycle de vie d'un document

```
  CLIENT                          SERVER                              ANALYSIS WORKER
  ──────                          ──────                              ───────────────

  textDocument/didOpen ────────► dispatcher::did_open
                                  │
                                  │ store.insert(uri, Document {
                                  │   rope, version, snapshot: None })
                                  │
                                  │ schedule_analyze(uri, version)
                                  │                                    ┌──────────────┐
                                  └──────────────────────────────────► │ spawn_       │
                                                                       │  blocking    │
                                                                       │ analyze()    │
                                                                       └──────┬───────┘
                                                                              │
                                                                       (5 - 150 ms)
                                                                              │
                                  store.write_if_newer(uri,            ◄──────┘
                                      version, new_snapshot)
                                  │
  publishDiagnostics ◄────────────┘

  textDocument/didChange ───────► dispatcher::did_change (FULL)
                                  │
                                  │ store.replace_text(uri, text, ver)
                                  │ // clears snapshot, keeps last_good
                                  │
                                  │ debouncer.kick(uri)
                                  │   - cancel previous spawn_blocking
                                  │   - sleep 200 ms
                                  │   - schedule_analyze(uri, ver)
                                  └─────────────────────────────────► (cancel previous,
                                                                       start new)
   ── meanwhile, request handlers ─────────────────────────────────────────────────────
                                                                       │
  textDocument/hover ────────────► dispatcher::hover                   │
                                   │                                   │
                                   │ snap = store.snapshot(uri)        │
                                   │ // returns Arc<Snapshot>          │
                                   │ // may be old (still analyzing)   │
                                   │ // or None (initial open)         │
                                   │                                   │
                                   │ providers::hover::compute(snap)   │
                                   │                                   │
                                   ◄ Hover response                    │
   ─────────────────────────────────────────────────────────────────── │
                                                                       │
                                  store.write_if_newer(uri,            ◄┘
                                      version, new_snapshot)
                                  │
  publishDiagnostics ◄────────────┘

   ── idle ─────────────────────────────────────────────────────────────────────────

  textDocument/didClose ─────────► dispatcher::did_close
                                  │
                                  │ store.remove(uri)
                                  │ debouncer.cancel(uri)
                                  │ publishDiagnostics(uri, [], None)
  publishDiagnostics(empty) ◄─────┘
```

**Invariants du cycle**

1. **Une seule analyse en vol par URI à un instant t.** Un nouveau didChange annule l'analyse précédente avant de programmer la sienne.
2. **Le snapshot est immutable une fois publié.** `Arc<AnalysisSnapshot>` cloné par chaque handler — pas de lock.
3. **Le snapshot porte sa version.** `store.write_if_newer(uri, version, snap)` rejette l'écriture si une version ≥ est déjà présente — pas de régression.
4. **Le `last_good_analysis` est versionné avec le texte qui l'a produit.** Un handler qui veut faire un fallback (cf. `code_actions`) demande explicitement `store.last_good_snapshot(uri)` qui retourne un `(Arc<Snapshot>, Arc<str>)` où la str est le **texte** sur lequel le HIR a été construit — pas le texte actuel.
5. **Aucun handler ne tient un lock sur le store pendant son travail.** Il prend un `Arc<Snapshot>` et relâche le lock immédiatement.

### §2.4 Schéma — concurrence

```
                                  ┌────────────────────────────┐
                                  │   Tokio runtime (multi)    │
                                  │   ────────────────────     │
                                  │   N worker threads          │
                                  │   (default = #CPU)          │
                                  └─────────────┬──────────────┘
                                                │
        ┌───────────────────────────────────────┼─────────────────────────────┐
        │                                       │                             │
        ▼                                       ▼                             ▼
  ┌─────────────┐                     ┌──────────────────┐         ┌──────────────────┐
  │  stdin      │                     │ handler task     │   ...   │ handler task     │
  │  reader     │                     │ (hover, goto…)   │         │ (rename, etc.)   │
  │  task       │                     │                  │         │                  │
  └──────┬──────┘                     └─────────┬────────┘         └─────────┬────────┘
         │                                      │                            │
         │ frames                               │                            │
         ▼                                      ▼                            ▼
   ┌──────────────────────────────────────────────────────────────────────────────┐
   │                              DocumentStore                                    │
   │   ─────────────────────────                                                   │
   │   Inner:  RwLock<HashMap<Url, Arc<DocumentState>>>                            │
   │     - read: snapshot(uri) -> clone Arc                                        │
   │     - write: insert/remove/replace_text — short critical sections             │
   │                                                                               │
   │   DocumentState (Arc-shared):                                                 │
   │     - rope: RwLock<Rope>          (mutated by didChange)                      │
   │     - version: AtomicI32                                                      │
   │     - snapshot: RwLock<Option<Arc<AnalysisSnapshot>>> (overwritten by worker) │
   │     - last_good: RwLock<Option<(Arc<AnalysisSnapshot>, Arc<str>)>>            │
   │     - debouncer_token: AtomicU64                                              │
   └────────────────────────┬─────────────────────────────────────────────────────┘
                            │
                            │ schedule_analyze(uri, version, token)
                            │
                            ▼
                ┌─────────────────────────────────┐
                │ tokio::task::spawn_blocking     │
                │ ────────────────────────────    │
                │ - reads (text, version)         │
                │   from DocumentState atomically │
                │ - runs lex+parse+sema           │
                │ - on completion, checks         │
                │   debouncer_token still equals  │
                │   the one when started          │
                │ - if equal AND version >= cur:  │
                │     store.publish(uri, snap)    │
                │ - else: drop result             │
                └─────────────────────────────────┘
```

**Règles de concurrence**

- **Aucun lock détenu pendant une opération longue.** Toute opération longue (analyse) prend un snapshot, relâche le lock, travaille, reprend le lock pour publier.
- **`Arc<AnalysisSnapshot>` partagé entre handlers.** Les handlers ne se bloquent pas entre eux — chaque handler lit son Arc et travaille en parallèle.
- **`DashMap` remplacé par `RwLock<HashMap>`.** DashMap est bien pour des accès dispersés mais ne donne pas de cohérence transactionnelle ; on en a besoin pour `write_if_newer`. Le RwLock est tenu < 10 µs (juste un get + clone Arc), pas de contention pratique.
- **Debouncer token atomique.** Quand un didChange arrive, on incrémente `debouncer_token` ; le spawn_blocking en cours le voit et abandonne sa publication.
- **Pas de mutex global.** Tout est `Arc<...>` + locks fine-grained par document.


---

## §3 Plan algorithmique — arbres d'appel par handler

Pour chaque handler : **R** (responsabilité), **Pre** (préconditions), **Post** (postconditions), arbre d'appels, cas pathologiques.

### §3.1 `textDocument/hover`

**R** : retourner la signature et la doc du symbole sous le curseur.
**Pre** : le snapshot peut être absent (durant l'analyse initiale).
**Post** : `Some(Hover)` ssi un nœud HIR à offset existe ET a une info hover-able ; `None` sinon. Jamais d'erreur.

```
handlers::hover
└─ session::store.snapshot(uri)               # Option<Arc<Snapshot>>
   ├─ None → return Ok(None)
   └─ Some(snap):
      ├─ conversion::position::to_byte(snap.rope, position) → offset
      │  └─ None (hors bornes) → return Ok(None)
      ├─ snap.span_index.smallest_enclosing(source_id, offset) → HirNodeId
      │  └─ None → return Ok(None)
      ├─ snap.expr_index.get(node_id) → &HirExpr
      │  └─ None → return Ok(None)
      └─ providers::hover::render(&expr, &snap)
         ├─ axle_hir::pretty::format_type(&expr.ty, &snap.hir)
         ├─ axle_hir::pretty::describe_kind(&expr.kind, &snap.hir)
         ├─ providers::hover::doc_comments::lookup(&expr, &snap)
         │   # (P1) docstring du symbole si Local/Param/Function/Method/Field
         └─ build markdown { type_block, kind_label, doc_block? }
         └─ return Ok(Some(Hover { contents: Markdown(...), range: span_to_range(expr.span) }))
```

**Différences avec l'implémentation actuelle** :
- `range` est fourni (était `None`). Permet à l'éditeur de highlight l'expression.
- `expr_index` remplace le `walk_hir_program` linéaire.
- `format_type` vient de `axle_hir::pretty`, pas du LSP.
- doc-comments ajoutés.

**Cas pathologiques couverts** :
- snapshot absent → `None`.
- position past EOF → `None`.
- offset matche une expression `Error` → on rend quand même un hover "type error here" plutôt que rien.
- offset entre deux tokens (espace) → `smallest_enclosing` retourne probablement le bloc englobant ; on filtre les expressions non-leafs → si l'expression est un `Block`, on renvoie None.

### §3.2 `textDocument/definition`

**R** : retourner la liste des locations où le symbole sous le curseur est défini.
**Pre** : snapshot peut être None.
**Post** : `Some(Vec<Location>)` ssi le symbole sous le curseur a une définition navigable.

```
handlers::definition
└─ snap = store.snapshot(uri)?
   ├─ offset = conversion::position::to_byte(snap.rope, position)?
   ├─ node = snap.span_index.smallest_enclosing(source_id, offset)?
   ├─ (expr, enclosing_fn) = snap.expr_index.get_with_fn(node)?
   └─ providers::navigation::definition::resolve(&expr, enclosing_fn, &snap)
      ├─ match &expr.kind:
      │   ├─ Local(id) → enclosing_fn.local_span(id)
      │   ├─ Param(id) → enclosing_fn.param_span(id)
      │   ├─ Global(id) → snap.hir.globals[id].span
      │   ├─ Call(c) → c.target.referenceable_function_id()
      │   │   .and_then(|fid| snap.hir.functions[fid].span)
      │   ├─ Field(f) → snap.hir.field_span(f.origin, f.index)  # méthode HIR
      │   ├─ SafeField(f) → idem
      │   ├─ ScopedPath { ns, .. } → snap.hir.types[ns].span    # B-08 fix requis
      │   ├─ StructInit(s) → snap.hir.types[s.ty].span
      │   ├─ Cast { to: User(t), .. } → snap.hir.types[t].span
      │   ├─ TypeCheck { against, .. } → snap.hir.types[against].span
      │   └─ _ → None
      └─ span_to_location(uri, span, &snap.source_map)
```

**Pour `textDocument/typeDefinition`** : variation qui retourne le span du **type** plutôt que de la déclaration :
- pour `Local(id)`, retourne le span du type, pas du local.
- pour `Call`, retourne le span du return type.

### §3.3 `textDocument/references`

**R** : retourner toutes les occurrences du symbole sous le curseur.
**Pre** : snapshot non-None.
**Post** : `Some(Vec<Location>)` incluant ou non la déclaration selon `include_declaration`.

```
handlers::references
└─ snap = store.snapshot(uri)?
   ├─ offset = conv::pos_to_byte(snap.rope, position)?
   ├─ node = snap.span_index.smallest_enclosing(snap.source_id, offset)?
   ├─ target = providers::navigation::references::classify(&snap, node)?
   │   # RefTarget enrichi: Local / Param / Global / Function / Method / Field / Type
   └─ providers::navigation::references::resolve(&snap, target, include_decl)
      ├─ if target ∈ snap.reference_index:
      │   return snap.reference_index.uses_of(target)  # O(1) → O(uses)
      ├─ else: fallback walk full HIR (legacy path)
      └─ map each Span → Location via snap.source_map
```

**Le `reference_index`** est construit une fois par analyse dans `indexing::reference_index::build`. C'est juste une `HashMap<Def, Vec<Span>>`. Coût constant à chaque hover/references après.

### §3.4 `textDocument/completion`

**R** : retourner les items pertinents au contexte du curseur.
**Pre** : snapshot peut être None (utilise `last_good_analysis` en fallback pour les symboles user).
**Post** : `Some(Vec<CompletionItem>)` adapté au contexte.

```
handlers::completion
└─ snap_opt = store.snapshot(uri)               # peut être None
   │            ou last_good si Snap absent
   ├─ position → offset
   ├─ context = providers::completion::context::detect(&snap_opt.rope, offset)
   │   # Inspection des 1-2 caractères avant le curseur dans la rope
   │   ├─ "...obj.|"  → MemberAccess { receiver_span: ... }
   │   ├─ "...Ns::|"  → ScopedPath { namespace_span: ... }
   │   ├─ "...use |"  → ImportPath
   │   ├─ "...new |"  → ConstructorName
   │   ├─ "...:"      → TypeContext  (après `let x: |` ou `fn f() : |`)
   │   ├─ inside string literal → None (pas de complétion)
   │   ├─ inside comment → None
   │   └─ _           → PlainExpression
   │
   └─ match context:
      ├─ MemberAccess { receiver_span } → providers::completion::members::items
      │   ├─ snap = snap_opt?
      │   ├─ receiver_offset = receiver_span.start
      │   ├─ rec_node = snap.span_index.smallest_enclosing(source, receiver_offset)?
      │   ├─ rec_expr = snap.expr_index.get(rec_node)?
      │   ├─ rec_ty = &rec_expr.ty
      │   └─ list_methods_and_fields(rec_ty, &snap.hir)
      │       ├─ HirType::User(t) → snap.hir.types[t] → fields + methods
      │       ├─ HirType::HeapOwned(inner) → recurse on inner (auto-deref)
      │       ├─ HirType::HeapShared(inner) → recurse + propose ref-counted ops
      │       ├─ HirType::Borrow(inner) → recurse
      │       ├─ HirType::String → stdlib methods on String
      │       ├─ HirType::Array{...} → length, iter, indexing helpers
      │       └─ HirType::Function(_) → call site help (cf. signatureHelp)
      │
      ├─ ScopedPath { namespace_span } → providers::completion::scoped::items
      │   ├─ resolve namespace_span → TypeId
      │   ├─ enum: list variants
      │   ├─ class: list static methods (P1 — vérifier qu'Axle a les statics)
      │   └─ stdlib module: list exports
      │
      ├─ ImportPath → providers::completion::imports::items
      │   └─ list stdlib modules + project files (P2)
      │
      ├─ ConstructorName → providers::completion::global::items filtered to Class types
      │
      ├─ TypeContext → providers::completion::global::items filtered to types
      │
      └─ PlainExpression → providers::completion::global::items
          ├─ keywords (from axle_lexer::KEYWORDS)
          ├─ in-scope locals + params + globals  (from sema's scope info)
          ├─ project user functions + types
          ├─ stdlib functions + types
          └─ snippets (for, if, fn, class) — providers::completion::snippets
```

**Note sur la détection de contexte** : on n'a pas besoin du parser pour ça. Une simple inspection rope des 2 derniers caractères suffit pour 95 % des cas. Pour les cas tordus (`x.foo. /* commentaire */ |`), on peut être imparfait — c'est acceptable, l'utilisateur ré-invoque la completion.

### §3.5 `textDocument/signatureHelp`

**R** : afficher la signature de l'appel courant, avec le paramètre actif highlight.
**Pre** : snapshot.
**Post** : `Some(SignatureHelp)` ssi le curseur est dans les parens d'un Call.

```
handlers::signature_help
└─ snap = store.snapshot(uri)?
   ├─ offset = conv::pos_to_byte(rope, pos)?
   ├─ call_hit = providers::signature_help::enclosing_call::find(&snap, offset)?
   │   ├─ snap.span_index.range(..=offset).rev() → walk back
   │   ├─ pour chaque entry: si HirExpr est un Call ET span.end > offset → hit
   │   └─ retourne le plus profond
   ├─ callee = snap.hir.resolve_call(&call_hit.target)?
   │   # méthode HIR centrale (cf. V-04)
   ├─ active = providers::signature_help::active_param::compute(
   │      &snap.rope, call_hit.span, offset)
   │   ├─ slice = rope[call_hit.span.start .. offset]
   │   ├─ find_paren_open(slice) → paren_pos (peut être absent si call sans parens? non, sema l'a typé Call)
   │   └─ count_commas_at_depth_zero(rope[paren_pos+1 .. offset]) → active
   └─ providers::signature_help::render::format(&callee, active, &snap.hir)
      ├─ label = axle_hir::pretty::format_signature(&callee, &snap.hir)
      ├─ parameters = callee.params.map(|p| ParameterInformation { ... })
      └─ active_parameter = Some(active.min(params.len() - 1))
```

**Cas pathologiques** :
- curseur juste après `(`, avant tout argument → active = 0.
- curseur après une virgule trailing → active = len(params) - 1 (LSP standard).
- variadic / default params : non géré aujourd'hui par Axle (à vérifier sema).
- appels imbriqués `f(g(|))` → on prend le plus profond (g), pas f.

### §3.6 `textDocument/rename` + `prepareRename`

**R prepareRename** : indiquer si le symbole sous le curseur est renommable, retourner la range de son identifiant.
**R rename** : appliquer le rename à toutes les occurrences (ou retourner une erreur structurée).

```
handlers::prepare_rename
└─ snap = store.snapshot(uri)?
   ├─ offset = conv::pos_to_byte(rope, pos)?
   ├─ node = snap.span_index.smallest_enclosing(src, offset)?
   ├─ target = providers::navigation::references::classify(&snap, node)?
   ├─ if !providers::refactor::rename::is_renameable(&target, &snap.hir):
   │     return Ok(None)
   ├─ ident_range = providers::refactor::identifier::word_at(&snap.rope, offset)?
   │   # Walk les caractères autour de offset tant que is_ident_char()
   └─ return Ok(Some(PrepareRenameResponse::RangeWithPlaceholder {
         range: lsp_range_from_bytes(rope, ident_range),
         placeholder: rope.byte_slice(ident_range).to_string(),
      }))


handlers::rename
└─ if !is_valid_identifier(new_name): return Err(InvalidParams(...))
   ├─ snap = store.snapshot(uri)?
   ├─ position → offset
   ├─ node = snap.span_index.smallest_enclosing(src, offset)?
   ├─ target = providers::navigation::references::classify(&snap, node)?
   ├─ providers::refactor::rename::check_collisions(&target, new_name, &snap)
   │   # appelle sema pour vérifier qu'un nom déjà pris dans le scope n'est pas réutilisé
   ├─ spans = snap.reference_index.uses_of(target).chain(decl_span(target))
   ├─ edits = spans.map(|s| TextEdit { range: ..., new_text: new_name })
   └─ Ok(Some(WorkspaceEdit { changes: { uri: edits }, ... }))
```

**Validations** :
- nom valide (lexer-level via `axle_lexer::is_identifier`).
- pas de collision avec un autre nom dans le même scope (sema-level).
- pas un synthétique (`::__`).
- pas un import stdlib.

**Cross-document (P2)** : quand le workspace_index aura indexé les .axle non-ouverts, on peut étendre `WorkspaceEdit.changes` à plusieurs URIs.

### §3.7 `textDocument/codeAction`

**R** : retourner les quick-fixes applicables aux diagnostics dans la range donnée.
**Pre** : snapshot ou last_good.
**Post** : `Some(Vec<CodeActionOrCommand>)`.

```
handlers::code_action
└─ snap = store.snapshot(uri).or(store.last_good(uri))?
   ├─ pour chaque diag dans params.context.diagnostics:
   │   ├─ code = diag.code → ErrorCode (via parse stable_id, pas Debug)
   │   └─ pour chaque QuickFix in code_actions::registry::for_code(code):
   │       └─ qf.candidates(&diag, &params, &snap)
   │           # le QuickFix consomme `diag.data` (JSON-encoded structured info
   │           # placé par diagnostics::publisher) — PAS le message texte.
   └─ return Some(...) if non-empty
```

**QuickFix registry** :
```
code_actions/registry.rs
  pub trait QuickFix {
      fn code(&self) -> ErrorCode;
      fn candidates(&self, diag: &Diagnostic, params: &CodeActionParams,
                    snap: &AnalysisSnapshot) -> Vec<CodeAction>;
  }
  pub fn for_code(code: ErrorCode) -> &'static [&'static dyn QuickFix] { ... }
```

**Comment passer les données structurées** : sema doit emettre des `SemanticError` qui portent un payload sérialisable (champ `data: Option<DiagnosticData>`). Le LSP encode ce payload dans `Diagnostic.data` (JSON). Au moment du code_action, on le décode. Voir §5.3.

### §3.8 `textDocument/documentHighlight`

**R** : highlight toutes les occurrences du symbole sous le curseur **dans le fichier courant**.
**Pre** : snapshot.
**Post** : `Some(Vec<DocumentHighlight>)`.

Identique à references mais limité au fichier courant, et avec un `kind: HighlightKind::{Read,Write,Text}`.

```
└─ classify(...) → target
   ├─ uses = snap.reference_index.uses_of(target)
   └─ pour chaque use:
       └─ kind = if assignment target then Write else Read
       └─ DocumentHighlight { range, kind: Some(...) }
```

Détection Read vs Write : un `Local(id)` qui est LHS d'un `Assign` → Write ; sinon Read.

### §3.9 `textDocument/foldingRange`

```
handlers::folding_range
└─ snap = store.snapshot(uri)?
   ├─ pour chaque fn dans snap.hir.functions:
   │     ranges.push(FoldingRange::for_block(fn.body, snap.source_map))
   ├─ pour chaque type/class:
   │     ranges.push(FoldingRange::for_type(...))
   ├─ rope-based scan pour folds de commentaires multi-lignes
   └─ return Some(ranges)
```

**Note** : les blocs HIR ne portent peut-être pas tous un span (à vérifier dans `axle_hir::stmt`). Si certains spans sont absents, on rope-scan en backup.

### §3.10 `textDocument/selectionRange`

Expand selection : étant donné un offset, retourner les `SelectionRange` parents (cursor → token → expression → statement → block → fn → file).

```
└─ snap = store.snapshot(uri)?
   ├─ offset → node via span_index
   ├─ remonter via ExprIndex.parents(node) → liste de spans
   └─ retourner la chaîne SelectionRange { range, parent: Some(...) }
```

Requiert `ExprIndex` à supporter `.parents()` → ajouter un `parent: HashMap<HirNodeId, HirNodeId>` à la construction.

### §3.11 `textDocument/callHierarchy/*`

```
prepare:
└─ classify cursor → RefTarget::Function(fid)
   └─ CallHierarchyItem { name, uri, range, ... }

incomingCalls(fid):
└─ snap.reference_index.callers_of(fid)
   ├─ pour chaque (caller_fid, call_span):
       └─ CallHierarchyIncomingCall { from: CallHierarchyItem(caller), fromRanges: [call_span] }

outgoingCalls(fid):
└─ snap.hir.functions[fid].body → walk → collect Call exprs
   └─ groupBy target_fid → outgoing items
```

Requiert d'enrichir `reference_index` : pour chaque fid, la liste des `(call_span, enclosing_fn)` qui l'appellent.

### §3.12 `textDocument/typeHierarchy/*`

```
prepare:
└─ classify cursor → RefTarget::Type(tid)
   └─ TypeHierarchyItem(tid)

subtypes(tid):
└─ snap.hir.types iter → si t.extends == tid OR tid ∈ t.implements → push

supertypes(tid):
└─ snap.hir.types[tid].extends + .implements → push
```

**Suppose** que `HirTypeDef::Class` porte `extends: Option<TypeId>` et `implements: Vec<TypeId>` (non vérifié dans cette passe). Si pas, l'API HIR doit être étendue.

### §3.13 `textDocument/inlayHint`

```
handlers::inlay_hint
└─ snap = store.snapshot(uri)?
   ├─ visible_range_bytes = conv::range_to_bytes(rope, range)
   ├─ hints = providers::inlay::let_decl::hints(&snap, visible_range_bytes)
   ├─ hints += providers::inlay::call_params::hints(&snap, visible_range_bytes)
   │   # pour `f(1, 2)`, annoter `a:` et `b:` devant les arguments
   ├─ hints += providers::inlay::implicit_return::hints(&snap, visible_range_bytes)
   │   # si fn a un return implicite, l'annoter
   └─ return Some(hints)
```

### §3.14 `textDocument/semanticTokens/full`

Identique à l'existant mais :
- Pré-calculé une fois par analyse dans `indexing::token_index`.
- Le handler ne fait que cloner le résultat (O(1)).
- Pour `StructInit`, sub-token sur le nom du type uniquement.

### §3.15 `textDocument/documentSymbol`, `workspace/symbol`

```
documentSymbol:
└─ snap.symbol_index.document_symbols(snap.source_id)

workspace/symbol:
└─ for each Arc<Snapshot> in store:
     snap.symbol_index.workspace_symbols_filtered(query)
   merge + rank by fuzzy score + truncate(200)
```

`SymbolIndex` est construit dans `indexing::symbol_index::build(&hir)` et porte directement les `DocumentSymbol` prêts à l'emploi.

### §3.16 Stratégie d'invalidation incrémentale

Aujourd'hui : full re-analyse à chaque didChange. Cible court terme (avant Salsa) :

1. **Per-document caching** :
   - Cache key = `(uri, hash(text))`.
   - `analyze_once_cached(uri, text)` : si `hash(text)` matche un snapshot existant, le retourner. Sinon, rebuild.
   - Bénéfice : retour rapide après un undo qui ramène le texte exact d'une analyse précédente.

2. **Phase-level caching** :
   - Cache `(hash(text)) → tokens`.
   - Cache `(hash(text)) → ast`.
   - Cache `(hash(text), stdlib_version) → hir`.
   - Bénéfice : un changement de whitespace en fin de fichier ne change pas l'AST → on saute le re-parse mais pas si le hash change. Marginal.

3. **Salsa (P3)** : invalide à grain fin (par fonction, par type) → la vraie victoire incrémentale.

**Choix court terme : option 1.** Simple, peu de code, gains visibles (undo/redo, switch d'onglet).

---

## §4 Plan d'implémentation ordonné

Chaque étape : **doit compiler et passer les tests existants**. Smoke test bash inclus.

### Étape 1 — Constantes et helpers centralisés (préparation)

**Objectif** : extraire ce qui sera dupliqué.

- Créer `src/constants.rs` : `AXLE_SOURCE: &str = "axle"`, `LSP_METHOD_HOVER: &str = "textDocument/hover"`, etc.
- Créer `src/errors.rs` avec `enum InternalError { ... }` (cf. §6.4).
- Ajouter `ErrorCode::stable_id()` dans `axle_sema::error::code`.
- Ajouter `HirCallTarget::referenceable_function_id()` dans `axle_hir::expr::call_target`.
- Ajouter `axle_hir::naming::{is_synthetic_function, is_synthetic_method}` (si pas déjà là).
- Migrer `diagnostics.rs::format!("{:?}", code)` → `code.stable_id()`.
- Migrer `code_actions.rs::format!("{:?}", E0002)` → `ErrorCode::E0002.stable_id()`.
- Migrer toutes les occurrences de `name.contains("::__")` vers le helper.

**Smoke test** :
```bash
cargo test -p axle_lsp -p axle_sema -p axle_hir --no-fail-fast
```
Doit passer sans régression. Aucun comportement utilisateur changé.

### Étape 2 — Fix UTF-16 dans `position_to_offset` (B-03)

- Ajouter `axle_diagnostics::source::column_utf16_to_bytes(line_text, utf16_col) -> u32`.
- Modifier `axle_lsp::conversions::position_to_offset` pour l'utiliser.
- Tester avec une source contenant `é`, `ñ`, emoji.

**Smoke test** :
```bash
cargo test -p axle_lsp utf16_position --no-fail-fast
```
Nouveau test : `let src = "// café\nfn main() : i32 { let x = 42; return x; }"` ; vérifier que `position_to_offset(Position::new(1, ...))` retourne le bon byte offset.

### Étape 3 — Fix `prepareRename` (B-01)

- Ajouter `providers::refactor::identifier::word_at(rope, offset) -> Option<(u32, u32, String)>`.
- Modifier `rename::prepare` pour utiliser `word_at`.
- Test : `prepare_rename_on_local_returns_range_and_placeholder` doit retourner `Some(...)` avec `placeholder == "x"`.

**Smoke test** :
```bash
cargo test -p axle_lsp tests::p1::prepare_rename --no-fail-fast
```

### Étape 4 — Fix `signatureHelp` active_param (B-02)

- Ajouter `providers::signature_help::active_param::compute(rope, call_span, cursor) -> u32`.
- Modifier `signature_help::signature_at`.
- Test : `signature_help_active_param_tracks_cursor` — `f(1, |2)` → active=1 ; `f(|1, 2)` → active=0.

**Smoke test** :
```bash
cargo test -p axle_lsp signature_help_active_param --no-fail-fast
```

### Étape 5 — Donnée structurée dans `SemanticError` (V-01, B-04)

**Côté sema** : ajouter `SemanticError::data: Option<DiagnosticData>`.
```rust
pub enum DiagnosticData {
    UndefinedName { name: String, kind: NameKind },
    WrongArgCount { expected: usize, actual: usize },
    UndefinedType { name: String },
    MissingField { struct_name: String, field: String },
    // ...
}
```

Modifier les factories E0002 / E0006 / etc. pour remplir `data`.

**Côté LSP diagnostics** : sérialiser `DiagnosticData` en JSON et le placer dans `Diagnostic.data`.

**Côté LSP code_actions** : décoder `diag.data` → `DiagnosticData` ; `code_actions::registry` dispatch.

**Smoke test** : `code_action_on_e0002_works_without_message_parsing` — passe une diag avec `data` mais un message arbitraire ("blah blah") → le code action doit toujours marcher.

### Étape 6 — `spawn_blocking` + race condition fix (B-18)

- Refactor `server::reanalyze` :
```rust
async fn reanalyze(&self, uri: Url, version: i32) {
    let text = self.store.text_at_version(&uri, version)?;
    let report = tokio::task::spawn_blocking(move || analyze_once(&text, &path))
        .await
        .ok()?;
    self.store.publish_if_newer(uri.clone(), version, report).await;
    self.client.publish_diagnostics(uri, diagnostics, Some(version)).await;
}
```
- `store.publish_if_newer` : compare-and-swap atomique sur la version.

**Smoke test** : test stress avec 100 didChange consécutifs ; vérifier que la version finale du report == version finale des changes.

### Étape 7 — Debouncing (P0)

- Per-URI `Debouncer { last_token: AtomicU64, pending: tokio::sync::Notify }`.
- `did_change` : incrémente le token, `sleep(200ms)`, si token toujours valide → `reanalyze`.

**Smoke test** : 10 didChange à 50 ms d'intervalle → 1 seul `analyze_once` doit avoir tourné.

### Étape 8 — Refactor `server.rs` en `handlers/` + `dispatcher.rs`

- Extraire chaque handler dans `handlers/{name}.rs`.
- Garder `dispatcher.rs` comme une routing layer ≤ 200 LoC.
- Pas de changement de comportement.

**Smoke test** : `cargo test -p axle_lsp` doit passer intégralement. Aucun test modifié.

### Étape 9 — Centraliser les pretty-prints

- Créer `axle_hir::pretty::{format_type, format_signature, describe_kind, describe_call_target}`.
- Migrer `hover.rs`, `completion.rs`, `document_symbols.rs`, `signature_help.rs` vers ces helpers.
- Supprimer les duplications.

**Smoke test** : grep `format!("fn {}({}".*` doit ne plus retourner qu'une seule occurrence dans `axle_hir/src/pretty`.

### Étape 10 — Indexes pré-construits (`indexing/`)

- `ExprIndex { by_node: HashMap<HirNodeId, &HirExpr>, fn_of: HashMap<HirNodeId, FunctionId>, parent: HashMap<HirNodeId, HirNodeId> }`.
- `ReferenceIndex { uses: HashMap<RefTarget, Vec<(HirNodeId, Span)>> }`.
- `SymbolIndex { document_symbols: Vec<DocumentSymbol>, workspace_symbols: Vec<SymbolInformation> }`.
- Construction dans `pipeline::analyze` après que sema retourne le HIR.
- Tous les handlers passent par ces indexes.

**Smoke test** : tests existants passent. Benchmark : `bench_hover_5kloc` < 5 ms.

### Étape 11 — `HirTypeDef.span` (B-08, B-09, V-06)

- Ajouter un champ `span: Span` à `HirTypeDef::{Class, Struct, Interface, Enum, Alias}`.
- Sema renseigne le span depuis l'AST.
- Migrer `goto::type_span`, `document_symbols::class_span`, `workspace_symbols::first_span` pour utiliser ce span.
- Supprimer les heuristiques "premier child".

**Smoke test** : un `struct Empty {}` doit apparaître dans `documentSymbol` avec un span valide ; goto-def sur `Empty` quelque part doit pointer vers la déclaration.

### Étape 12 — Stdlib loader sans panic (B-10)

- `stdlib::stdlib() -> &'static StdlibMetadata` devient `stdlib::stdlib() -> Result<&'static StdlibMetadata, StdlibLoadError>`.
- `analyze_once` vérifie ; si erreur, log + envoie `showMessage` au client + utilise une stdlib vide.

**Smoke test** : injection d'un binaire stdlib corrompu (via feature flag de test) → le serveur démarre, log l'erreur, et continue.

### Étape 13 — Completion contextuelle (B-06, P1)

- `providers::completion::context::detect`.
- 4 modes : MemberAccess / ScopedPath / TypeContext / PlainExpression.
- Implémenter le mode MemberAccess (le plus impactant).
- Snippets pour les keywords.

**Smoke test** : `let x = "hello"; x.|` doit lister les méthodes de String, pas tous les keywords.

### Étape 14 — Nouveaux providers (P1)

- typeDefinition, implementation, documentHighlight, foldingRange, selectionRange.
- Capabilities mises à jour.

### Étape 15 — Hover doc-comments (P1)

- Parser doit conserver les doc-comments (`///`) et les attacher aux déclarations dans l'AST.
- Sema les propage dans le HIR (champs `doc: Option<String>` sur HirFunction, HirField, HirTypeDef).
- Hover les rend en markdown.

### Étape 16 — Call hierarchy / Type hierarchy (P2)

- `reference_index` étendu (callers_of, called_by).
- Providers.

### Étape 17 — Workspace index (P2)

- File crawler au boot : trouve tous les `.axle` sous `RootUri`.
- Indexe en arrière-plan.
- workspace/symbol cherche dans cet index, pas juste les fichiers ouverts.

### Étape 18 — Pull model diagnostics (P2)

- `textDocument/diagnostic` + `workspace/diagnostic`.

### Étape 19 — Cancellation `$/cancelRequest`

- Map `requestId → CancellationToken`.
- Handlers vérifient la token et bail out.

### Étape 20 — Telemetry (P2)

- Counter par méthode (`metrics` crate ou manuel).
- p99 latency.
- Export via `$/axle/metrics` (custom).

---

## §5 Invariants LSP ↔ sema

### §5.1 Ce que le LSP peut présumer du HIR sortant de sema

1. **Tous les `HirExpr.ty` sont concrets** — jamais `Inferred`, `Pending`, ou équivalent. Confirmé par la doc en tête de `axle_hir::expr` : *"every expression carries a concrete type"*.

2. **`HirExpr.id` est globalement unique au sein d'un `HirProgram`.** L'unicité est requise par `SpanIndex` (clé du BTreeMap) et `ExprIndex` (clé du HashMap). À renforcer côté sema si pas déjà documenté.

3. **Les spans dans le HIR sont valides** : `span.source()` est soit `SourceId::ANONYMOUS`, soit un id présent dans le `SourceMap` fourni à `analyze_once`. Les byte offsets sont dans `[0, source.text.len()]`.

4. **Les `HirCallTarget` sont déjà résolus** — un `Function(fid)` pointe vers une fonction qui existe dans `hir.functions`. Un `Method { class, method }` pointe vers `hir.types[class].methods[method.0]` (à valider — invariant non écrit, cf. B-07).

5. **`hir.functions[fid].id == fid`** pour tout `fid`. Garanti par `push_function` (vu dans `program/mod.rs`).

6. **`hir.types[i].0 == TypeId::new(i)`** pour tout i. Garanti par `add_type`.

7. **Le `HirProgram` est immutable une fois retourné par sema.** Aucun analyseur post-sema ne le modifie. Cohérent avec l'architecture HIR-first décrite dans `axle_sema/src/lib.rs`.

8. **Les diagnostics retournés par sema sont triés par span de début.** (à confirmer dans `axle_sema::hir_builder::*` — non vérifié). Si oui, le LSP n'a pas à les trier ; si non, le publisher du LSP doit le faire pour des UX cohérentes.

### §5.2 Ce que sema doit exposer pour servir le LSP (API publique requise)

#### §5.2.1 Déjà exposé (suffisant)

- `axle_sema::analyze_with_opts(&Program, AnalyzeOptions) -> SemanticResult<HirProgram>`.
- `axle_sema::AnalyzeOptions::with_stdlib(&StdlibMetadata).with_inline_trivial(bool)`.
- `axle_sema::span_index::SpanIndex::build(&HirProgram)`.
- `SpanIndex::smallest_enclosing(SourceId, offset) -> Option<HirNodeId>`.
- `SemanticError { code, message, span, hint }`.
- `ErrorCode` enum.

#### §5.2.2 À ajouter pour P0/P1

**[P0] `ErrorCode::stable_id() -> &'static str`** :
```rust
impl ErrorCode {
    pub fn stable_id(&self) -> &'static str {
        match self {
            E0001 => "E0001",
            E0002 => "E0002",
            // ...
        }
    }
    pub fn from_stable_id(s: &str) -> Option<Self> { ... }
}
```
Élimine `format!("{:?}", code)`.

**[P0] `SemanticError.data: Option<DiagnosticData>`** :
```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum DiagnosticData {
    UndefinedName { name: String, kind: NameKind, // Local/Function/Type
                    candidates: Option<Vec<String>> },
    WrongArgCount { expected: usize, actual: usize, callee_name: String },
    UndefinedType { name: String, candidates: Option<Vec<String>> },
    MissingField { type_name: String, field: String, available: Vec<String> },
    DuplicateDeclaration { name: String, first_span: Span },
    // ... un variant par famille d'erreurs ayant besoin d'un quickfix
}

pub struct SemanticError {
    pub code: ErrorCode,
    pub message: String,
    pub span: Span,
    pub hint: Option<String>,
    pub data: Option<DiagnosticData>,  // ← nouveau
}
```
Le LSP encode `data` dans `Diagnostic.data` (JSON) pour quickfixes sans parsing de message.

**[P1] `axle_hir::pretty::format_type / format_signature / describe_kind`** :
```rust
pub fn format_type(ty: &HirType, hir: &HirProgram) -> String;
pub fn format_signature(f: &HirFunction, hir: &HirProgram) -> String;
pub fn describe_kind(kind: &HirExprKind, hir: &HirProgram) -> String;
```
Côté `axle_hir::pretty` plutôt que dans `axle_sema::pretty` parce que ces helpers sont consommés par LSP + sema + codegen + futur formatter — ils appartiennent au HIR.

**[P1] `HirCallTarget::referenceable_function_id() -> Option<FunctionId>`** :
```rust
impl HirCallTarget {
    pub fn referenceable_function_id(&self) -> Option<FunctionId> {
        match self {
            HirCallTarget::Function(fid) => Some(*fid),
            _ => None,
        }
    }
}
```

**[P1] `HirProgram::resolve_method(class: TypeId, method: MethodId) -> Option<&HirFunction>`** :
Inscrit l'invariant *"MethodId.0 est l'index dans le `methods` array de la classe"*.

**[P1] `HirProgram::field_span(class: TypeId, index: u32) -> Option<Span>`** :
Encapsule l'accès. Évite que le LSP marche dans la structure interne.

**[P1] `HirTypeDef.span: Span`** :
Champ direct. Élimine les heuristiques "premier child".

**[P1] `axle_hir::naming::{is_synthetic_function, is_synthetic_method, ctor_name, dtor_name}`** :
Le module existe déjà (vu dans `axle_hir::lib`). Y placer les helpers.

**[P1] `axle_lexer::KEYWORDS: &[&str]`** :
Single source of truth pour les keywords du langage.

**[P1] `axle_lexer::is_identifier(s: &str) -> bool`** :
Validation côté lexer plutôt que dupliquée dans `rename.rs`.

**[P1] Doc-comments dans le HIR** :
Champs `doc: Option<String>` sur `HirFunction`, `HirField`, `HirTypeDef`, `HirParameter`, `HirLocal`. Le parser doit déjà parser les doc-comments → sema les propage.

#### §5.2.3 À ajouter pour P2

**`HirProgram::scope_at(node: HirNodeId) -> ScopeInfo`** :
Pour la completion contextuelle, le LSP doit savoir *"quels symboles sont in-scope à ce point ?"*. Aujourd'hui le LSP devine. Sema doit exposer un index.

```rust
pub struct ScopeInfo {
    pub locals: Vec<(LocalId, &str, &HirType)>,
    pub params: Vec<(ParamId, &str, &HirType)>,
    pub globals: Vec<(GlobalId, &str, &HirType)>,
    pub in_scope_types: Vec<(TypeId, &str)>,
    pub in_scope_functions: Vec<(FunctionId, &str)>,
}
```

**`HirProgram::callers_of(fid: FunctionId) -> Vec<HirNodeId>`** :
Pour call hierarchy. Pré-calculable durant sema.

### §5.3 Contrats stricts à respecter

#### Contrat 1 — Pas de drift de diagnostics

> **Tout diagnostic visible par l'utilisateur dans l'éditeur a été produit par `axle_sema`, `axle_parser`, ou `axle_lexer`. Le LSP ne crée jamais de diagnostic.**

Conséquences :
- `code_actions.rs` ne crée pas de diagnostic.
- `rename.rs` retourne des `jsonrpc::Error` pour les refus, **pas des `Diagnostic`** publiés. Bon comportement actuel.
- Les codes E0xxx visibles correspondent exactement à `ErrorCode::*` ; pas de "drift de catalogue".

#### Contrat 2 — Encodage stable des codes

> **`Diagnostic.code` est une chaîne `Exxxx` ou `Pxxxx` ou `Lxxxx` (pour Sema / Parser / Lexer), produite par `code.stable_id()`. Jamais par `Debug`.**

Le client peut parser cette chaîne pour grouper / filtrer / linker vers la doc.

#### Contrat 3 — Pas de réimplémentation

> **Toute logique du langage (résolution de noms, vérification de types, validation d'identifiants, format de types, naming conventions) vit dans `axle_sema`, `axle_hir`, ou `axle_lexer`. Le LSP consomme.**

Cf. V-01 à V-09.

#### Contrat 4 — Spans véridiques

> **Tout span dans le HIR retourné par sema pointe vers un byte offset valide dans une `SourceFile` du `SourceMap` qui était fourni en input, ou vers `SourceId::ANONYMOUS` (synthétique).**

Le LSP filtre `is_anonymous()` avant d'envoyer une `Location` au client.

#### Contrat 5 — Pas de codegen

> **Le LSP ne charge jamais LLVM. Aucune dépendance sur `axle_codegen` dans `Cargo.toml`.**

Vérifiable par grep ; déjà respecté aujourd'hui.

#### Contrat 6 — Layering R-06

D'après ce que je peux inférer des module declarations (`.claude/docs` non lu), le layering attendu est :

```
axle_diagnostics  ◄── axle_hir  ◄── axle_sema  ◄── axle_lsp
                                          ▲
                                          └── axle_codegen (ne sert pas au LSP)
axle_lexer ◄── axle_parser ◄── axle_sema
axle_common ◄── tous
axle_stdlib  → axle_hir::stdlib_metadata (via bincode)
```

Le LSP est en bout de chaîne sur la branche de tooling. Il ne dépend que de `axle_diagnostics`, `axle_hir`, `axle_lexer`, `axle_parser`, `axle_sema`, `axle_stdlib`. **C'est respecté aujourd'hui** (vu dans `Cargo.toml`).

---

## §6 Annexes

### §6.1 Capabilities LSP — déclaration cible (`server::capabilities::build`)

```rust
ServerCapabilities {
    // Sync
    text_document_sync: Some(TextDocumentSyncCapability::Options(
        TextDocumentSyncOptions {
            open_close: Some(true),
            change: Some(TextDocumentSyncKind::FULL),   // INCREMENTAL en P3
            will_save: None,
            will_save_wait_until: None,
            save: Some(TextDocumentSyncSaveOptions::Supported(true)),
        }
    )),

    // Navigation
    hover_provider: Some(HoverProviderCapability::Simple(true)),
    definition_provider: Some(OneOf::Left(true)),
    type_definition_provider: Some(TypeDefinitionProviderCapability::Simple(true)),
    implementation_provider: Some(ImplementationProviderCapability::Simple(true)),
    declaration_provider: Some(DeclarationCapability::Simple(false)),  // pas distinct de definition
    references_provider: Some(OneOf::Left(true)),
    document_highlight_provider: Some(OneOf::Left(true)),

    // Symbols
    document_symbol_provider: Some(OneOf::Left(true)),
    workspace_symbol_provider: Some(OneOf::Left(true)),

    // Completion
    completion_provider: Some(CompletionOptions {
        resolve_provider: Some(true),     // pour doc lazy
        trigger_characters: Some(vec![".".into(), ":".into(), "(".into(), "<".into()]),
        all_commit_characters: None,
        work_done_progress_options: WorkDoneProgressOptions::default(),
        completion_item: Some(CompletionOptionsCompletionItem {
            label_details_support: Some(true),
        }),
    }),

    // Signatures
    signature_help_provider: Some(SignatureHelpOptions {
        trigger_characters: Some(vec!["(".into(), ",".into()]),
        retrigger_characters: Some(vec![")".into()]),
        work_done_progress_options: WorkDoneProgressOptions::default(),
    }),

    // Refactoring
    rename_provider: Some(OneOf::Right(RenameOptions {
        prepare_provider: Some(true),
        work_done_progress_options: WorkDoneProgressOptions::default(),
    })),
    code_action_provider: Some(CodeActionProviderCapability::Options(
        CodeActionOptions {
            code_action_kinds: Some(vec![
                CodeActionKind::QUICKFIX,
                CodeActionKind::REFACTOR_EXTRACT,    // P2
                CodeActionKind::REFACTOR_INLINE,     // P2
                CodeActionKind::SOURCE_ORGANIZE_IMPORTS, // P2
            ]),
            resolve_provider: Some(false),
            work_done_progress_options: WorkDoneProgressOptions::default(),
        }
    )),

    // Highlighting
    semantic_tokens_provider: Some(SemanticTokensServerCapabilities::SemanticTokensOptions(
        SemanticTokensOptions {
            legend: SemanticTokensLegend { token_types: TOKEN_TYPES.into(), token_modifiers: TOKEN_MODIFIERS.into() },
            range: Some(true),
            full: Some(SemanticTokensFullOptions::Delta { delta: true }),
            work_done_progress_options: WorkDoneProgressOptions::default(),
        }
    )),

    // Folding & selection
    folding_range_provider: Some(FoldingRangeProviderCapability::Simple(true)),
    selection_range_provider: Some(SelectionRangeProviderCapability::Simple(true)),

    // Hierarchy
    call_hierarchy_provider: Some(CallHierarchyServerCapability::Simple(true)),
    type_hierarchy_provider: Some(TypeHierarchyServerCapability::Simple(true)),

    // Inlay
    inlay_hint_provider: Some(OneOf::Left(true)),

    // Diagnostics (P2, pull model)
    diagnostic_provider: Some(DiagnosticServerCapabilities::Options(
        DiagnosticOptions {
            identifier: Some("axle".into()),
            inter_file_dependencies: false,
            workspace_diagnostics: true,
            work_done_progress_options: WorkDoneProgressOptions::default(),
        }
    )),

    workspace: Some(WorkspaceServerCapabilities {
        workspace_folders: Some(WorkspaceFoldersServerCapabilities {
            supported: Some(true),
            change_notifications: Some(OneOf::Left(true)),
        }),
        file_operations: None,
    }),

    ..ServerCapabilities::default()
}
```

### §6.2 Constantes centralisées à créer (`src/constants.rs`)

```rust
//! All hardcoded strings used by axle_lsp. No `&'static str` literal
//! should appear elsewhere in the crate.

// ── Source identifier for diagnostics ───────────────────────────────────
pub const DIAGNOSTIC_SOURCE: &str = "axle";

// ── Trigger characters ──────────────────────────────────────────────────
pub const COMPLETION_TRIGGERS: &[&str] = &[".", ":", "(", "<"];
pub const SIGNATURE_TRIGGERS: &[&str] = &["(", ","];
pub const SIGNATURE_RETRIGGERS: &[&str] = &[")"];

// ── Semantic token legend ───────────────────────────────────────────────
pub mod tokens {
    use tower_lsp::lsp_types::SemanticTokenType;
    pub const TOKEN_TYPES: &[SemanticTokenType] = &[
        SemanticTokenType::VARIABLE,
        SemanticTokenType::PARAMETER,
        SemanticTokenType::FUNCTION,
        SemanticTokenType::METHOD,
        SemanticTokenType::PROPERTY,
        SemanticTokenType::TYPE,
        SemanticTokenType::CLASS,
        SemanticTokenType::INTERFACE,
        SemanticTokenType::ENUM,
        SemanticTokenType::ENUM_MEMBER,
        SemanticTokenType::STRING,
        SemanticTokenType::NUMBER,
        SemanticTokenType::KEYWORD,
        SemanticTokenType::OPERATOR,
        SemanticTokenType::COMMENT,
    ];
    pub const TYPE_INDEX_VARIABLE: u32   = 0;
    pub const TYPE_INDEX_PARAMETER: u32  = 1;
    pub const TYPE_INDEX_FUNCTION: u32   = 2;
    pub const TYPE_INDEX_METHOD: u32     = 3;
    pub const TYPE_INDEX_PROPERTY: u32   = 4;
    pub const TYPE_INDEX_TYPE: u32       = 5;
    pub const TYPE_INDEX_CLASS: u32      = 6;
    pub const TYPE_INDEX_INTERFACE: u32  = 7;
    pub const TYPE_INDEX_ENUM: u32       = 8;
    pub const TYPE_INDEX_ENUM_MEMBER: u32 = 9;
    pub const TYPE_INDEX_STRING: u32     = 10;
    pub const TYPE_INDEX_NUMBER: u32     = 11;
    pub const TYPE_INDEX_KEYWORD: u32    = 12;
    pub const TYPE_INDEX_OPERATOR: u32   = 13;
    pub const TYPE_INDEX_COMMENT: u32    = 14;

    pub const TOKEN_MODIFIERS: &[tower_lsp::lsp_types::SemanticTokenModifier] = &[
        tower_lsp::lsp_types::SemanticTokenModifier::DECLARATION,
        tower_lsp::lsp_types::SemanticTokenModifier::READONLY,
        tower_lsp::lsp_types::SemanticTokenModifier::STATIC,
        tower_lsp::lsp_types::SemanticTokenModifier::ASYNC,
    ];
}

// ── Tuning knobs ────────────────────────────────────────────────────────
pub const DEBOUNCE_MS: u64 = 200;
pub const MAX_WORKSPACE_SYMBOLS: usize = 200;
pub const MAX_QUICKFIX_SUGGESTIONS: usize = 3;
pub const MAX_LEVENSHTEIN_DISTANCE: usize = 3;
pub const COMPLETION_HARD_CAP: usize = 1000;

// ── Server identity ─────────────────────────────────────────────────────
pub const SERVER_NAME: &str = "axle-lsp";
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

// ── Logging filter default ──────────────────────────────────────────────
pub const DEFAULT_LOG_FILTER: &str = "axle_lsp=info,axle_sema=warn,axle_parser=warn";

// ── Telemetry (P2) ──────────────────────────────────────────────────────
pub const METRICS_METHOD: &str = "$/axle/metrics";
```

### §6.3 Conventions de naming

- **Modules** : `snake_case`, descriptifs, sans abréviation cryptique. `inlay_hints` ✓, `inlay` ✓, `inh` ✗.
- **Fichiers de provider** : nommés par feature (`definition.rs`, `references.rs`), pas par méthode LSP (pas `text_document_definition.rs`).
- **Handlers** : préfixés par le verbe LSP : `did_open.rs`, `did_change.rs`. Pour les requêtes : on garde le nom court (`hover.rs` dans `handlers/`).
- **Types publics** :
  - Structs représentant un état : `*Snapshot`, `*State`, `*Store`.
  - Structs représentant une action : `*Action`, `*Edit`, `*Builder`.
  - Enums tagging : `*Kind`, `*Mode`, `*Variant`.
  - Erreurs : `*Error`.
- **Fonctions** :
  - Computation principal : `compute_*`, `resolve_*`, `build_*`.
  - Lookup : `find_*`, `get_*`, `lookup_*`.
  - Side-effects : `publish_*`, `schedule_*`, `cancel_*`.
- **Conversions** : `pos_to_byte`, `byte_to_pos`, `span_to_range`, `range_to_span`. Symétrie obligatoire.
- **Pas de god struct `LspState`** — séparer par rôle (`DocumentStore`, `DiagnosticPublisher`, `Debouncer`).
- **Pas de `Manager` ou `Helper`** dans les noms — trop vague.

### §6.4 Catalogue des erreurs internes (`src/errors.rs`)

Ce catalogue couvre les erreurs **du LSP lui-même** — celles qui ne viennent pas de sema/parser/lexer. Elles sont loggées via tracing mais **jamais publiées au client comme `Diagnostic`** (cf. Contrat 1).

```rust
#[derive(Debug, thiserror::Error)]
pub enum InternalError {
    // ── L1xxx : I/O et environnement ──
    #[error("L1001: stdlib metadata blob is corrupt: {0}")]
    StdlibCorrupt(#[source] bincode::Error),
    #[error("L1002: failed to deserialize semantic error data attached to diagnostic: {0}")]
    DiagDataDeserialize(#[source] serde_json::Error),

    // ── L2xxx : transport / session ──
    #[error("L2001: unknown document URI: {0}")]
    UnknownDocument(Url),
    #[error("L2002: document version regression (stored={stored}, incoming={incoming})")]
    VersionRegression { stored: i32, incoming: i32 },
    #[error("L2003: position {position:?} out of range for document (lines={lines}, last_line_len={last})")]
    PositionOutOfRange { position: Position, lines: usize, last: usize },

    // ── L3xxx : analyse ──
    #[error("L3001: spawn_blocking task failed: {0}")]
    AnalysisTaskFailed(#[source] tokio::task::JoinError),
    #[error("L3002: analysis cancelled by newer request")]
    AnalysisCancelled,

    // ── L4xxx : conversion ──
    #[error("L4001: byte offset {offset} exceeds UTF-16 representable range")]
    Utf16OffsetOverflow { offset: u32 },
    #[error("L4002: span source id {source:?} not in current SourceMap")]
    UnknownSourceId { source: SourceId },

    // ── L5xxx : refactoring ──
    #[error("L5001: cannot reconstitute identifier at byte offset {offset}")]
    IdentifierUnreadable { offset: u32 },
    #[error("L5002: rename target not supported: {0}")]
    UnsupportedRenameTarget(&'static str),
    #[error("L5003: rename would collide with `{name}` already declared at {span:?}")]
    RenameCollision { name: String, span: Span },

    // ── L9xxx : panics capturés ──
    #[error("L9001: handler `{method}` panicked")]
    HandlerPanic { method: &'static str },
}
```

Codes L1xxx-L9xxx pour différencier des Exxxx (sema), Pxxxx (parser), Lxxxx (lexer — collision à résoudre, peut-être renommer en LXxxx pour LSP).

**Politique** :
- `InternalError` jamais publié au client.
- Loggé via `tracing::error!` ou `warn!`.
- `panic_guard` log `HandlerPanic` et continue.
- Pour les erreurs visibles par l'utilisateur (rename impossible), on convertit en `jsonrpc::Error` avec un message clair, **pas** de `Diagnostic`.

### §6.5 Préparation des extensions VSCode / JetBrains

**Côté LSP** :
- Toutes les capabilities sont déclarées proprement → l'extension n'a pas à les "deviner".
- `serverInfo.name = "axle-lsp"`, `version` lu depuis Cargo.
- Custom extensions exposées via méthodes `$/axle/*` :
  - `$/axle/metrics` (P2) : retourne `{ requests_total, p99_latency_ms, errors_total }`.
  - `$/axle/clearCache` (debug) : force le re-build des indexes.
  - `$/axle/explainError` : reçoit un `Exxxx` et retourne la doc longue.
- Notifications custom :
  - `$/axle/serverReady` : envoyé après le boot, pour que l'extension active des fonctionnalités dépendantes.
  - `$/axle/indexBuilt` : workspace_index prêt.

**Côté extensions** (hors scope ici mais à prévoir) :
```
editors/
├── vscode/
│   ├── package.json
│   ├── tsconfig.json
│   ├── src/
│   │   └── extension.ts        # LanguageClient(stdio → axle-lsp binary)
│   └── syntaxes/
│       └── axle.tmLanguage.json
└── jetbrains/
    └── plugin.xml              # générique LSP via IntelliJ LSP API
```

### §6.6 Plan de tests post-refactor

Tests à ajouter :

```rust
// Smoke
test_server_starts_without_panic_on_missing_stdlib  // B-10
test_diagnostics_versioned_match_text                // B-18 race
test_concurrent_did_change_no_data_race              // stress

// Conversion
test_position_to_offset_utf16_with_accent            // B-03
test_position_to_offset_utf16_with_emoji
test_position_to_offset_roundtrip                    // symétrie

// PrepareRename
test_prepare_rename_on_local_returns_word_range       // B-01
test_prepare_rename_on_keyword_returns_none

// SignatureHelp
test_signature_help_active_param_at_first_arg          // B-02
test_signature_help_active_param_after_comma
test_signature_help_active_param_in_nested_call

// CodeAction
test_code_action_does_not_parse_message_text         // V-01
test_code_action_uses_structured_data
test_code_action_e0014_undefined_type
test_code_action_e0006_wrong_argc

// Completion contextuelle
test_completion_after_dot_lists_methods               // B-06
test_completion_after_double_colon_lists_static_members
test_completion_in_string_literal_returns_empty
test_completion_in_comment_returns_empty
test_completion_after_let_keyword_lists_no_keywords
test_completion_after_colon_lists_types

// Folding
test_folding_range_for_function_body
test_folding_range_for_class

// SelectionRange
test_selection_range_expands_through_parent_exprs

// CallHierarchy
test_call_hierarchy_incoming_finds_all_callers
test_call_hierarchy_outgoing_finds_all_callees

// Empty types
test_document_symbol_includes_empty_struct           // B-08
test_goto_definition_on_empty_class_navigates        // B-09

// Index correctness
test_expr_index_is_complete_after_analysis
test_reference_index_is_correct_for_locals
test_reference_index_is_correct_for_methods

// Perf benchmarks (criterion, non bloquants mais informatifs)
bench_hover_5kloc_under_5ms
bench_completion_5kloc_under_20ms
bench_full_pipeline_5kloc_under_150ms
```

### §6.7 Récapitulatif des dépendances **bidirectionnelles**

| Demande LSP | Demande à sema/HIR | Justification |
|---|---|---|
| Élimination du `format!("{:?}", code)` | `ErrorCode::stable_id()` | Encodage stable |
| Élimination du `message.split_once("Undefined")` | `SemanticError.data: Option<DiagnosticData>` | Données structurées |
| Élimination de `format_type` dans hover/completion | `axle_hir::pretty::format_type` | Single source of truth |
| Élimination de `match call.target { Function(...) }` partout | `HirCallTarget::referenceable_function_id()` | Helper enum |
| Élimination des `methods.get(method.0 as usize)` | `HirProgram::resolve_method` | Invariant centralisé |
| Élimination de `fields.first()?` pour les spans de type | `HirTypeDef.span` | Donnée propre |
| Élimination de `name.contains("::__")` | `axle_hir::naming::is_synthetic_*` | Single source |
| Élimination de `KEYWORDS` dupliqué | `axle_lexer::KEYWORDS` re-exported | Single source |
| Élimination de `is_valid_identifier` | `axle_lexer::is_identifier` | Single source |
| Completion contextuelle | `HirProgram::scope_at(node)` | Sema sait, LSP demande |
| Call hierarchy | `HirProgram::callers_of(fid)` | Pré-calcul possible côté sema |
| Hover docs | Doc-comments dans HIR | Parser → sema → HIR |

---

## §7 Conclusion & ordre de livraison recommandé

**Sprint 1 (1 semaine)** — Étapes 1-7 : nettoyage des bugs critiques (UTF-16, prepareRename, signatureHelp, race conditions, no-panic stdlib, debouncing, refactor server). À la fin, le LSP est utilisable en prod single-file sans surprise.

**Sprint 2 (1 semaine)** — Étapes 8-12 : refactor structurel (handlers/providers/indexing/conversion), API sema enrichie (stable_id, data, pretty), HirTypeDef.span. Les features existantes restent identiques pour l'utilisateur, mais le code est prêt à grandir.

**Sprint 3 (1.5 semaine)** — Étapes 13-16 : completion contextuelle, typeDefinition, implementation, documentHighlight, foldingRange, selectionRange, callHierarchy, typeHierarchy. Le LSP atteint la parité avec rust-analyzer/tsserver sur les features standard.

**Sprint 4 (1 semaine)** — Étapes 17-20 : workspace indexing, pull-model diagnostics, cancellation, telemetry. Le LSP supporte les projets multi-fichiers.

**Sprint 5+** — VSCode extension, JetBrains plugin, Salsa, formatter.

---

**Fin du document.**

Pour ouvrir des questions ou demander une seconde passe ciblée :
- sur `.claude/docs/` (notamment `12-TOOLING-LSP.md` qui semble exister mais n'a pas été lu) ;
- sur les samples `compile_pass` / `compile_fail` (cas pathologiques manqués) ;
- sur le pipeline complet sema (LowerCtx, AnalyzeOptions exact, ce que les transforms peuvent muter) — pour valider que l'API `analyze_with_opts` est stable pour le LSP ;
- sur axle_parser (pour B-08 et l'error recovery) ;

merci de me joindre uniquement ces fichiers ciblés — l'audit gagne en précision proportionnellement.
