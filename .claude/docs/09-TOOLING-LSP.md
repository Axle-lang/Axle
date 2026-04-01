# 09 — TOOLING & LSP (nexus_lsp)

> **Destinataire** : Agent Claude Code
> **Objectif** : Implémenter le Language Server Protocol pour Nexus, les plugins IDE, le formatter et le linter.
> **Prérequis** : Compilateur fonctionnel (phases 01-08)
> **Crate** : `crates/nexus_lsp/`, `crates/nexus_fmt/`, `crates/nexus_lint/`
> **Estimation** : 1-1.5 mois

---

## SOMMAIRE

1. [Architecture LSP](#1-architecture-lsp)
2. [Protocole et transport](#2-protocole-et-transport)
3. [Features LSP à implémenter](#3-features-lsp)
4. [Diagnostic en temps réel](#4-diagnostic-en-temps-réel)
5. [Auto-complétion](#5-auto-complétion)
6. [Go to Definition / References](#6-go-to-definition)
7. [Hover information](#7-hover-information)
8. [Formatter (nexus fmt)](#8-formatter)
9. [Linter (nexus lint)](#9-linter)
10. [Plugin VSCode](#10-plugin-vscode)
11. [Plugin JetBrains](#11-plugin-jetbrains)
12. [Critères de validation](#12-critères-de-validation)

---

## 1. Architecture LSP

### Principe

Un seul binaire `nexus-lsp` qui communique avec n'importe quel IDE via le protocole LSP standard (JSON-RPC sur stdio).

```
┌─────────────┐   JSON-RPC/stdio   ┌──────────────────┐
│   VSCode    │ ◄─────────────────► │   nexus-lsp      │
│   Neovim    │                     │                  │
│   JetBrains │                     │  ┌────────────┐  │
└─────────────┘                     │  │ nexus_lexer│  │
                                    │  │ nexus_parser│ │
                                    │  │ nexus_sema │  │
                                    │  │ nexus_safety│ │
                                    │  └────────────┘  │
                                    └──────────────────┘
```

### Crate Rust

```toml
# crates/nexus_lsp/Cargo.toml
[dependencies]
nexus_lexer = { path = "../nexus_lexer" }
nexus_parser = { path = "../nexus_parser" }
nexus_ast = { path = "../nexus_ast" }
nexus_sema = { path = "../nexus_sema" }
nexus_safety = { path = "../nexus_safety" }
tower-lsp = "0.20"          # Framework LSP pour Rust
tokio = { version = "1", features = ["full"] }
serde_json = "1"
dashmap = "6"               # Concurrent HashMap pour le state
ropey = "1"                 # Rope data structure pour les documents
```

### State du serveur

```rust
use dashmap::DashMap;
use ropey::Rope;

pub struct NexusLanguageServer {
    /// Documents ouverts : URI → contenu
    documents: DashMap<String, DocumentState>,
    /// Cache des analyses par fichier
    analysis_cache: DashMap<String, AnalysisResult>,
}

pub struct DocumentState {
    pub content: Rope,
    pub version: i32,
    pub tokens: Option<Vec<SpannedToken>>,
    pub ast: Option<Program>,
    pub typed_ast: Option<TypedProgram>,
    pub diagnostics: Vec<Diagnostic>,
}

pub struct AnalysisResult {
    pub symbols: SymbolTable,
    pub errors: Vec<CompileError>,
    pub warnings: Vec<CompileWarning>,
}
```

---

## 2. Protocole et Transport

### Initialisation

```rust
use tower_lsp::{LspService, Server};
use tower_lsp::jsonrpc::Result;
use tower_lsp::lsp_types::*;

#[tower_lsp::async_trait]
impl LanguageServer for NexusLanguageServer {
    async fn initialize(&self, _: InitializeParams) -> Result<InitializeResult> {
        Ok(InitializeResult {
            capabilities: ServerCapabilities {
                text_document_sync: Some(TextDocumentSyncCapability::Kind(
                    TextDocumentSyncKind::INCREMENTAL,
                )),
                completion_provider: Some(CompletionOptions {
                    trigger_characters: Some(vec![".".into(), ":".into(), "<".into(), "\"".into()]),
                    ..Default::default()
                }),
                hover_provider: Some(HoverProviderCapability::Simple(true)),
                definition_provider: Some(OneOf::Left(true)),
                references_provider: Some(OneOf::Left(true)),
                document_formatting_provider: Some(OneOf::Left(true)),
                rename_provider: Some(OneOf::Left(true)),
                diagnostic_provider: Some(DiagnosticServerCapabilities::Options(
                    DiagnosticOptions::default(),
                )),
                ..Default::default()
            },
            ..Default::default()
        })
    }

    async fn shutdown(&self) -> Result<()> { Ok(()) }
}
```

### Main

```rust
#[tokio::main]
async fn main() {
    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    let (service, socket) = LspService::new(|client| NexusLanguageServer::new(client));
    Server::new(stdin, stdout, socket).serve(service).await;
}
```

---

## 3. Features LSP à Implémenter

### Par priorité

| Feature | Priorité | Difficulté | Méthode LSP |
|---------|----------|------------|-------------|
| Diagnostics (erreurs en temps réel) | P0 | Moyenne | `textDocument/publishDiagnostics` |
| Syntax highlighting | P0 | Faible | TextMate grammar (.tmLanguage) |
| Auto-complétion | P0 | Moyenne | `textDocument/completion` |
| Go to Definition | P0 | Moyenne | `textDocument/definition` |
| Hover (info au survol) | P1 | Faible | `textDocument/hover` |
| Find References | P1 | Moyenne | `textDocument/references` |
| Rename symbol | P1 | Moyenne | `textDocument/rename` |
| Document formatting | P1 | Faible | `textDocument/formatting` |
| Code actions (quick fixes) | P2 | Élevée | `textDocument/codeAction` |
| Signature help | P2 | Moyenne | `textDocument/signatureHelp` |

---

## 4. Diagnostic en Temps Réel

### Pipeline d'analyse incrémentale

```rust
async fn on_change(&self, uri: &str) {
    let doc = self.documents.get(uri).unwrap();
    let source = doc.content.to_string();

    // 1. Lex
    let tokens = match nexus_lexer::tokenize(&source) {
        Ok(t) => t,
        Err(lex_errors) => {
            self.publish_lex_errors(uri, &lex_errors).await;
            return;
        }
    };

    // 2. Parse
    let ast = match nexus_parser::parse(tokens.clone(), &source) {
        Ok(a) => a,
        Err(parse_errors) => {
            self.publish_parse_errors(uri, &parse_errors).await;
            return;
        }
    };

    // 3. Semantic analysis (type check, exception check)
    let (typed_ast, sema_errors) = nexus_sema::analyze(&ast);

    // 4. Safety analysis
    let safety_warnings = nexus_safety::analyze(&typed_ast);

    // 5. Combiner et publier
    let mut diagnostics = Vec::new();
    for err in &sema_errors {
        diagnostics.push(to_lsp_diagnostic(err, DiagnosticSeverity::ERROR));
    }
    for warn in &safety_warnings {
        diagnostics.push(to_lsp_diagnostic(warn, DiagnosticSeverity::WARNING));
    }

    self.client.publish_diagnostics(uri_to_url(uri), diagnostics, None).await;

    // 6. Mettre en cache
    self.analysis_cache.insert(uri.to_string(), AnalysisResult {
        symbols: typed_ast.symbol_table.clone(),
        errors: sema_errors,
        warnings: safety_warnings,
    });
}
```

### Conversion Span → LSP Position

```rust
fn span_to_range(source: &str, span: Span) -> Range {
    let start = offset_to_position(source, span.start as usize);
    let end = offset_to_position(source, span.end as usize);
    Range { start, end }
}

fn offset_to_position(source: &str, offset: usize) -> Position {
    let mut line = 0u32;
    let mut col = 0u32;
    for (i, c) in source.char_indices() {
        if i == offset { break; }
        if c == '\n' { line += 1; col = 0; }
        else { col += 1; }
    }
    Position { line, character: col }
}
```

### Debounce

Ne pas relancer l'analyse à chaque frappe. Attendre 300ms d'inactivité :

```rust
use tokio::time::{sleep, Duration};

async fn did_change(&self, params: DidChangeTextDocumentParams) {
    let uri = params.text_document.uri.to_string();
    // Mettre à jour le contenu
    self.update_document(&uri, &params.content_changes);
    // Debounce : annuler le timer précédent, en lancer un nouveau
    self.schedule_analysis(&uri, Duration::from_millis(300)).await;
}
```

---

## 5. Auto-Complétion

### Sources de complétion

| Trigger | Type de complétion | Source |
|---------|-------------------|--------|
| `.` après expr | Champs de struct/class, méthodes | Type résolu de l'expression |
| Début de mot | Variables locales, fonctions, types | Scope courant |
| `"` après import from | Modules disponibles | Filesystem + stdlib |
| `<` après type | Arguments generics | Contraintes du type |
| `@` | Annotations connues | Liste fixe + custom |

### Implémentation

```rust
async fn completion(&self, params: CompletionParams) -> Result<Option<CompletionResponse>> {
    let uri = params.text_document_position.text_document.uri.to_string();
    let position = params.text_document_position.position;

    let doc = self.documents.get(&uri).unwrap();
    let source = doc.content.to_string();
    let offset = position_to_offset(&source, position);

    // Déterminer le contexte
    let context = self.get_completion_context(&source, offset);

    let items = match context {
        CompletionContext::DotAccess(expr_type) => {
            self.complete_fields_and_methods(&expr_type)
        }
        CompletionContext::Identifier(prefix) => {
            self.complete_in_scope(&uri, offset, &prefix)
        }
        CompletionContext::ImportPath(partial) => {
            self.complete_import_path(&partial)
        }
        CompletionContext::Annotation => {
            self.complete_annotations()
        }
        _ => vec![],
    };

    Ok(Some(CompletionResponse::Array(items)))
}

fn complete_in_scope(&self, uri: &str, offset: usize, prefix: &str) -> Vec<CompletionItem> {
    let mut items = vec![];
    if let Some(analysis) = self.analysis_cache.get(uri) {
        // Variables locales
        for symbol in analysis.symbols.visible_at(offset) {
            if symbol.name.starts_with(prefix) {
                items.push(CompletionItem {
                    label: symbol.name.clone(),
                    kind: Some(symbol_to_completion_kind(&symbol.kind)),
                    detail: Some(symbol.type_string()),
                    ..Default::default()
                });
            }
        }
    }

    // Mots-clés
    for kw in NEXUS_KEYWORDS {
        if kw.starts_with(prefix) {
            items.push(CompletionItem {
                label: kw.to_string(),
                kind: Some(CompletionItemKind::KEYWORD),
                ..Default::default()
            });
        }
    }

    items
}

fn complete_fields_and_methods(&self, expr_type: &NexusType) -> Vec<CompletionItem> {
    let mut items = vec![];
    match expr_type {
        NexusType::Named { name, .. } => {
            // Chercher la struct/class correspondante
            if let Some(decl) = self.find_type_declaration(name) {
                match decl {
                    TypeDecl::Struct(s) => {
                        for field in &s.fields {
                            items.push(CompletionItem {
                                label: field.name.clone(),
                                kind: Some(CompletionItemKind::FIELD),
                                detail: Some(format!("{}", field.field_type)),
                                ..Default::default()
                            });
                        }
                    }
                    TypeDecl::Class(c) => {
                        for member in &c.members {
                            match member {
                                ClassMember::Field(f) => { /* ajouter field */ }
                                ClassMember::Method(m) => {
                                    items.push(CompletionItem {
                                        label: m.name.clone(),
                                        kind: Some(CompletionItemKind::METHOD),
                                        detail: Some(m.signature_string()),
                                        insert_text: Some(format!("{}($0)", m.name)),
                                        insert_text_format: Some(InsertTextFormat::SNIPPET),
                                        ..Default::default()
                                    });
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        // Complétion pour Future<T>
        NexusType::Future(_) => {
            items.push(CompletionItem { label: "await".into(), kind: Some(CompletionItemKind::METHOD), .. });
            items.push(CompletionItem { label: "then".into(), .. });
            items.push(CompletionItem { label: "catch".into(), .. });
        }
        _ => {}
    }
    items
}
```

---

## 6. Go to Definition

```rust
async fn goto_definition(&self, params: GotoDefinitionParams) -> Result<Option<GotoDefinitionResponse>> {
    let uri = params.text_document_position_params.text_document.uri.to_string();
    let position = params.text_document_position_params.position;

    let doc = self.documents.get(&uri).unwrap();
    let source = doc.content.to_string();
    let offset = position_to_offset(&source, position);

    // Trouver le token à cette position
    let token = self.find_token_at(&uri, offset);

    if let Some(Token::Identifier(name)) = token {
        // Chercher la définition dans la table des symboles
        if let Some(analysis) = self.analysis_cache.get(&uri) {
            if let Some(symbol) = analysis.symbols.find_definition(&name, offset) {
                return Ok(Some(GotoDefinitionResponse::Scalar(Location {
                    uri: url_from_path(&symbol.file),
                    range: span_to_range(&source, symbol.definition_span),
                })));
            }
        }
    }

    Ok(None)
}
```

---

## 7. Hover Information

Au survol d'un identifiant, afficher son type et sa documentation :

```rust
async fn hover(&self, params: HoverParams) -> Result<Option<Hover>> {
    let uri = params.text_document_position_params.text_document.uri.to_string();
    let position = params.text_document_position_params.position;
    let offset = position_to_offset(&self.get_source(&uri), position);

    let token = self.find_token_at(&uri, offset);

    if let Some(Token::Identifier(name)) = token {
        if let Some(analysis) = self.analysis_cache.get(&uri) {
            if let Some(symbol) = analysis.symbols.find_at(&name, offset) {
                let markdown = format!(
                    "```nexus\n{}\n```\n\n{}",
                    symbol.signature_string(),
                    symbol.doc_comment.unwrap_or_default()
                );
                return Ok(Some(Hover {
                    contents: HoverContents::Markup(MarkupContent {
                        kind: MarkupKind::Markdown,
                        value: markdown,
                    }),
                    range: Some(span_to_range(&self.get_source(&uri), symbol.usage_span)),
                }));
            }
        }
    }

    Ok(None)
}
```

---

## 8. Formatter (nexus fmt)

### Crate séparé : `nexus_fmt`

```
crates/nexus_fmt/
├── Cargo.toml
├── src/
│   ├── lib.rs
│   ├── formatter.rs     # Logique de formatting
│   └── config.rs        # Options (indentation, line width, etc.)
```

### Règles de formatting

```rust
pub struct FormatConfig {
    pub indent_size: usize,          // Default: 4
    pub max_line_width: usize,       // Default: 100
    pub trailing_comma: bool,         // Default: true (dans struct fields, params)
    pub brace_style: BraceStyle,     // Default: SameLine
    pub space_before_colon: bool,    // Default: false  (var x: i32 pas var x : i32)
}

pub enum BraceStyle {
    SameLine,    // function foo() {
    NextLine,    // function foo()\n{
}
```

### Règles concrètes

```
1. Indentation : 4 espaces, jamais de tabs
2. Accolades : même ligne que la déclaration
3. Virgule trailing dans les struct fields et les params multiligne
4. Un espace après : dans les types (var x: i32)
5. Un espace autour des opérateurs (a + b, pas a+b)
6. Pas d'espace après ( et avant )
7. Ligne vide entre les déclarations top-level
8. Pas de lignes vides consécutives (max 1)
9. Imports groupés en haut du fichier
10. Annotations sur la ligne précédente
```

### Implémentation

Le formatter travaille sur l'AST, pas sur le texte brut :

```rust
pub fn format(source: &str, config: &FormatConfig) -> Result<String, Vec<FormatError>> {
    let tokens = nexus_lexer::tokenize(source)?;
    let ast = nexus_parser::parse(tokens, source)?;
    let mut formatter = Formatter::new(config);
    formatter.format_program(&ast);
    Ok(formatter.output())
}
```

### CLI

```bash
nexus fmt main.nx              # Formate un fichier (écrit en place)
nexus fmt --check main.nx      # Vérifie sans modifier (retourne erreur si pas formaté)
nexus fmt src/                  # Formate récursivement
```

---

## 9. Linter (nexus lint)

### Crate : `nexus_lint`

Analyse statique au-delà du type checking — bonnes pratiques et style.

### Règles du linter

| Règle | ID | Sévérité | Description |
|-------|-----|----------|-------------|
| Unused variable | `W001` | Warning | Variable déclarée mais jamais utilisée |
| Unused import | `W002` | Warning | Import non utilisé |
| Shadowed variable | `W003` | Warning | Variable locale qui masque une variable externe |
| Empty catch | `W004` | Warning | `catch (E e) {}` sans traitement |
| Dead code | `W005` | Warning | Code après un `return`, `throw`, `break` |
| Unnecessary mutex | `W006` | Info | Variable `shared` utilisée dans un seul thread |
| Large allocation | `W007` | Info | `malloc` de plus de 100MB sans vérification |
| Missing defer | `W008` | Warning | `malloc` sans `defer free` et pas auto-defer |
| Immut not used | `W009` | Info | `var` qui pourrait être `immut` (jamais modifié) |
| Unreachable match | `W010` | Warning | Branche match jamais atteinte |

### Implémentation

```rust
pub fn lint(ast: &TypedProgram) -> Vec<LintWarning> {
    let mut warnings = vec![];
    
    let mut unused_checker = UnusedVariableChecker::new();
    unused_checker.visit_program(ast);
    warnings.extend(unused_checker.warnings());

    let mut dead_code_checker = DeadCodeChecker::new();
    dead_code_checker.visit_program(ast);
    warnings.extend(dead_code_checker.warnings());

    // ... autres checkers

    warnings
}
```

### CLI

```bash
nexus lint main.nx             # Lint un fichier
nexus lint src/                # Lint récursivement
nexus lint --fix main.nx       # Auto-fix les warnings fixables
```

---

## 10. Plugin VSCode

### Structure

```
nexus-vscode/
├── package.json
├── syntaxes/
│   └── nexus.tmLanguage.json    # Syntax highlighting
├── language-configuration.json   # Brackets, comments, auto-close
└── src/
    └── extension.ts              # Point d'entrée, lance le LSP
```

### TextMate Grammar (syntaxes/nexus.tmLanguage.json)

```json
{
    "scopeName": "source.nexus",
    "fileTypes": ["nx", "nex"],
    "patterns": [
        { "include": "#comments" },
        { "include": "#keywords" },
        { "include": "#types" },
        { "include": "#strings" },
        { "include": "#numbers" },
        { "include": "#annotations" },
        { "include": "#operators" }
    ],
    "repository": {
        "keywords": {
            "match": "\\b(function|var|immut|mut|class|struct|interface|enum|if|else|for|while|do|switch|case|default|match|return|break|continue|import|export|from|spawn|shared|atomic|volatile|synchronized|try|catch|throw|throws|defer|unset|malloc|free|new|as|is|of|in|true|false|null|void|this|super|extends|implements|constructor|ptr)\\b",
            "name": "keyword.control.nexus"
        },
        "types": {
            "match": "\\b(i8|i16|i32|i64|u8|u16|u32|u64|f32|f64|bool|char|string|void)\\b",
            "name": "support.type.nexus"
        },
        "strings": {
            "begin": "\"",
            "end": "\"",
            "name": "string.quoted.double.nexus",
            "patterns": [
                { "match": "\\\\.", "name": "constant.character.escape.nexus" },
                { "begin": "\\$\\{", "end": "\\}", "name": "meta.interpolation.nexus" }
            ]
        },
        "numbers": {
            "match": "\\b(0[xX][0-9a-fA-F_]+|0[bB][01_]+|0[oO][0-7_]+|[0-9][0-9_]*(\\.[0-9_]+)?([eE][+-]?[0-9]+)?)\\b",
            "name": "constant.numeric.nexus"
        },
        "annotations": {
            "match": "@[a-zA-Z_][a-zA-Z0-9_]*",
            "name": "entity.name.function.decorator.nexus"
        },
        "comments": {
            "patterns": [
                { "match": "///.*$", "name": "comment.line.documentation.nexus" },
                { "match": "//.*$", "name": "comment.line.double-slash.nexus" },
                { "begin": "/\\*", "end": "\\*/", "name": "comment.block.nexus" }
            ]
        }
    }
}
```

### language-configuration.json

```json
{
    "comments": {
        "lineComment": "//",
        "blockComment": ["/*", "*/"]
    },
    "brackets": [
        ["{", "}"],
        ["[", "]"],
        ["(", ")"],
        ["<", ">"]
    ],
    "autoClosingPairs": [
        { "open": "{", "close": "}" },
        { "open": "[", "close": "]" },
        { "open": "(", "close": ")" },
        { "open": "\"", "close": "\"" },
        { "open": "'", "close": "'" },
        { "open": "<", "close": ">", "notIn": ["string"] }
    ],
    "surroundingPairs": [
        ["{", "}"], ["[", "]"], ["(", ")"], ["\"", "\""], ["'", "'"]
    ],
    "indentationRules": {
        "increaseIndentPattern": "\\{\\s*$",
        "decreaseIndentPattern": "^\\s*\\}"
    }
}
```

### Extension TypeScript

```typescript
// src/extension.ts
import * as vscode from 'vscode';
import { LanguageClient, LanguageClientOptions, ServerOptions } from 'vscode-languageclient/node';

let client: LanguageClient;

export function activate(context: vscode.ExtensionContext) {
    const serverPath = context.asAbsolutePath('nexus-lsp');

    const serverOptions: ServerOptions = {
        command: serverPath,
        args: [],
    };

    const clientOptions: LanguageClientOptions = {
        documentSelector: [
            { scheme: 'file', language: 'nexus' },
        ],
    };

    client = new LanguageClient('nexus', 'Nexus Language Server', serverOptions, clientOptions);
    client.start();
}

export function deactivate(): Thenable<void> | undefined {
    if (!client) return undefined;
    return client.stop();
}
```

### package.json

```json
{
    "name": "nexus-lang",
    "displayName": "Nexus Language",
    "description": "Nexus programming language support",
    "version": "0.1.0",
    "engines": { "vscode": "^1.85.0" },
    "categories": ["Programming Languages"],
    "activationEvents": ["onLanguage:nexus"],
    "main": "./out/extension.js",
    "contributes": {
        "languages": [{
            "id": "nexus",
            "aliases": ["Nexus", "nexus"],
            "extensions": [".nx", ".nex"],
            "configuration": "./language-configuration.json"
        }],
        "grammars": [{
            "language": "nexus",
            "scopeName": "source.nexus",
            "path": "./syntaxes/nexus.tmLanguage.json"
        }]
    }
}
```

---

## 11. Plugin JetBrains

Architecture plus simple : TextMate bundle + LSP bridge.

```
nexus-jetbrains/
├── plugin.xml
├── src/
│   └── NexusLspServerDescriptor.kt
└── resources/
    └── textmate/
        └── nexus.tmLanguage.json   # Même fichier que VSCode
```

```kotlin
// NexusLspServerDescriptor.kt
class NexusLspServerDescriptor : ProjectWideLspServerDescriptor("Nexus") {
    override fun createCommandLine(): GeneralCommandLine {
        return GeneralCommandLine("nexus-lsp")
    }
    override fun isSupportedFile(file: VirtualFile): Boolean {
        return file.extension == "nx" || file.extension == "nex"
    }
}
```

---

## 12. Critères de Validation

- [ ] `nexus-lsp` démarre et se connecte via stdio (JSON-RPC)
- [ ] Diagnostics en temps réel : erreurs de type affichées dans l'IDE < 500ms
- [ ] Auto-complétion : champs de struct après `.`, variables in-scope
- [ ] Go to Definition : Ctrl+Click sur une fonction/variable → saute à la déclaration
- [ ] Hover : survol affiche le type et la doc
- [ ] Formatter : `nexus fmt` produit un output déterministe
- [ ] Linter : détecte les variables non utilisées et le dead code
- [ ] Plugin VSCode : syntax highlighting correct pour tous les tokens
- [ ] Plugin VSCode : auto-fermeture des brackets, indentation automatique
- [ ] Performance : analyse d'un fichier de 1000 lignes en < 200ms

### Prochaine étape → Stabilisation & release v0.1
