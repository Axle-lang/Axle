# 12 — TOOLING & LSP (axle_lsp)

> **Destinataire** : Agent Claude Code
> **Objectif** : Implémenter le Language Server Protocol pour Axle, les plugins IDE, le formatter et le linter.
> **Prérequis** : Compilateur fonctionnel (phases 01-07)
> **Crates** : `crates/axle_lsp/`, `crates/axle_fmt/`, `crates/axle_lint/`
> **Layer** : L4 — Interface (comme axle_cli)
> **Estimation** : 1-1.5 mois

---

## SOMMAIRE

1. [Architecture LSP](#1-architecture-lsp)
2. [Protocole et transport](#2-protocole-et-transport)
3. [Features LSP par priorité](#3-features-lsp)
4. [Diagnostic en temps réel](#4-diagnostic-en-temps-réel)
5. [Auto-complétion](#5-auto-complétion)
6. [Go to Definition / References](#6-go-to-definition)
7. [Hover information](#7-hover-information)
8. [Formatter (axle fmt)](#8-formatter)
9. [Linter (axle lint)](#9-linter)
10. [Plugin VSCode](#10-plugin-vscode)
11. [Plugin JetBrains](#11-plugin-jetbrains)
12. [Critères de validation](#12-critères-de-validation)

---

## 1. Architecture LSP

### Principe

Un seul binaire `axle-lsp` qui communique avec n'importe quel IDE via LSP standard (JSON-RPC sur stdio).

```
┌─────────────┐   JSON-RPC/stdio   ┌──────────────────────┐
│   VSCode    │ ◄─────────────────► │      axle-lsp        │
│   Neovim    │                     │                      │
│   JetBrains │                     │  ┌────────────────┐  │
└─────────────┘                     │  │ axle_lexer     │  │
                                    │  │ axle_parser    │  │
                                    │  │ axle_sema      │  │
                                    │  │ axle_safety    │  │
                                    │  └────────────────┘  │
                                    └──────────────────────┘
```

### Cargo.toml

```toml
# crates/axle_lsp/Cargo.toml
[dependencies]
axle_common  = { path = "../axle_common" }
axle_ast     = { path = "../axle_ast" }
axle_lexer   = { path = "../axle_lexer" }
axle_parser  = { path = "../axle_parser" }
axle_sema    = { path = "../axle_sema" }
axle_safety  = { path = "../axle_safety" }
tower-lsp    = "0.20"
tokio        = { version = "1", features = ["full"] }
serde_json   = "1"
dashmap      = "6"      # Concurrent HashMap pour le state
ropey        = "1"      # Rope data structure pour édition incrémentale
```

**Note** : axle_lsp est une exception architecturale autorisée — il a besoin de L2 pour l'analyse incrémentale. Ce n'est pas du code de production du compilateur, c'est un outil L4.

### State du serveur

```rust
use dashmap::DashMap;
use ropey::Rope;
use axle_common::{TypedProgram, SafeProgram};

pub struct AxleLanguageServer {
    client:         tower_lsp::Client,
    documents:      DashMap<String, DocumentState>,
    analysis_cache: DashMap<String, AnalysisResult>,
    stdlib_decls:   Vec<axle_ast::Declaration>,   // Chargés une fois au démarrage
}

pub struct DocumentState {
    pub content:     Rope,
    pub version:     i32,
    pub tokens:      Option<Vec<axle_lexer::SpannedToken>>,
    pub ast:         Option<axle_ast::Program>,
    pub typed:       Option<TypedProgram>,
    pub diagnostics: Vec<tower_lsp::lsp_types::Diagnostic>,
}

pub struct AnalysisResult {
    pub typed:    Option<TypedProgram>,
    pub errors:   Vec<axle_common::SemanticError>,
    pub warnings: Vec<axle_common::SafetyError>,
}
```

---

## 2. Protocole et Transport

### Initialisation

```rust
use tower_lsp::{LspService, Server, jsonrpc::Result};
use tower_lsp::lsp_types::*;

#[tower_lsp::async_trait]
impl LanguageServer for AxleLanguageServer {
    async fn initialize(&self, _: InitializeParams) -> Result<InitializeResult> {
        Ok(InitializeResult {
            capabilities: ServerCapabilities {
                text_document_sync: Some(TextDocumentSyncCapability::Kind(
                    TextDocumentSyncKind::INCREMENTAL,
                )),
                completion_provider: Some(CompletionOptions {
                    trigger_characters: Some(vec![
                        ".".into(),   // obj.field
                        ":".into(),   // Type declaration
                        "<".into(),   // Generic args
                        "\"".into(),  // String imports
                        "@".into(),   // Annotations
                    ]),
                    resolve_provider: Some(true),
                    ..Default::default()
                }),
                hover_provider:      Some(HoverProviderCapability::Simple(true)),
                definition_provider: Some(OneOf::Left(true)),
                references_provider: Some(OneOf::Left(true)),
                rename_provider:     Some(OneOf::Left(true)),
                document_formatting_provider: Some(OneOf::Left(true)),
                code_action_provider: Some(CodeActionProviderCapability::Simple(true)),
                signature_help_provider: Some(SignatureHelpOptions {
                    trigger_characters: Some(vec!["(".into(), ",".into()]),
                    ..Default::default()
                }),
                ..Default::default()
            },
            server_info: Some(ServerInfo {
                name: "axle-lsp".into(),
                version: Some(env!("CARGO_PKG_VERSION").into()),
            }),
        })
    }

    async fn initialized(&self, _: InitializedParams) {
        // Charger la stdlib une seule fois
        self.client.log_message(MessageType::INFO, "Axle LSP initialized").await;
    }

    async fn shutdown(&self) -> Result<()> { Ok(()) }
}
```

### main

```rust
#[tokio::main]
async fn main() {
    let stdin  = tokio::io::stdin();
    let stdout = tokio::io::stdout();

    // Pré-charger la stdlib (une fois)
    let stdlib_decls = load_stdlib_declarations().unwrap_or_default();

    let (service, socket) = LspService::new(|client| {
        AxleLanguageServer::new(client, stdlib_decls)
    });

    Server::new(stdin, stdout, socket).serve(service).await;
}
```

---

## 3. Features LSP par Priorité

| Feature | Priorité | Difficulté | Méthode LSP |
|---------|----------|------------|-------------|
| Diagnostics (erreurs temps réel) | P0 | Moyenne | `textDocument/publishDiagnostics` |
| Syntax highlighting | P0 | Faible | TextMate grammar (`.tmLanguage.json`) |
| Auto-complétion | P0 | Moyenne | `textDocument/completion` |
| Go to Definition | P0 | Moyenne | `textDocument/definition` |
| Hover (type + doc au survol) | P1 | Faible | `textDocument/hover` |
| Find References | P1 | Moyenne | `textDocument/references` |
| Rename symbol | P1 | Moyenne | `textDocument/rename` |
| Document formatting | P1 | Faible | `textDocument/formatting` |
| Signature help | P2 | Moyenne | `textDocument/signatureHelp` |
| Code actions (quick fixes) | P2 | Élevée | `textDocument/codeAction` |

---

## 4. Diagnostic en Temps Réel

### Pipeline d'analyse incrémentale

```rust
impl AxleLanguageServer {
    async fn analyze_document(&self, uri: &str) {
        let source = {
            let doc = self.documents.get(uri).unwrap();
            doc.content.to_string()
        };

        let mut diagnostics = Vec::new();

        // ─── 1. Lex ───
        let tokens = match axle_lexer::tokenize(&source) {
            Ok(t) => t,
            Err(lex_errors) => {
                for e in &lex_errors {
                    diagnostics.push(compile_error_to_diagnostic(e, &source));
                }
                self.publish(&uri, diagnostics).await;
                return;
            }
        };

        // ─── 2. Parse ───
        let ast = match axle_parser::parse(tokens.clone(), source.clone()) {
            Ok(a) => a,
            Err(parse_errors) => {
                for e in &parse_errors {
                    diagnostics.push(compile_error_to_diagnostic(e, &source));
                }
                self.publish(&uri, diagnostics).await;
                return;
            }
        };

        // ─── 3. Semantic analysis ───
        let typed = match axle_sema::analyze(&ast, &self.stdlib_decls) {
            Ok(t) => t,
            Err(sema_errors) => {
                for e in &sema_errors {
                    diagnostics.push(sema_error_to_diagnostic(e, &source));
                }
                self.publish(&uri, diagnostics).await;
                return;
            }
        };

        // ─── 4. Safety analysis ───
        match axle_safety::analyze(&typed) {
            Ok(safe) => {
                self.analysis_cache.insert(uri.to_string(), AnalysisResult {
                    typed: Some(typed),
                    errors: vec![],
                    warnings: vec![],
                });
            }
            Err(safety_errors) => {
                for e in &safety_errors {
                    diagnostics.push(safety_error_to_diagnostic(e, &source));
                }
            }
        }

        self.publish(&uri, diagnostics).await;
    }

    async fn publish(&self, uri: &str, diagnostics: Vec<Diagnostic>) {
        self.client.publish_diagnostics(
            Url::parse(uri).unwrap(),
            diagnostics,
            None,
        ).await;
    }
}
```

### Conversion erreur → diagnostic LSP

```rust
fn sema_error_to_diagnostic(error: &axle_common::SemanticError, source: &str) -> Diagnostic {
    let (span, message, code) = match error {
        SemanticError::TypeMismatch { span, expected, found, .. } => (
            *span,
            format!("Type mismatch: expected `{}`, found `{}`", axle_type_name(expected), axle_type_name(found)),
            "E0210",
        ),
        SemanticError::UndefinedVariable { span, name } => (
            *span,
            format!("Undefined variable '{}'", name),
            "E0200",
        ),
        SemanticError::NullAssignedToNonNullable { span, type_name } => (
            *span,
            format!("Cannot assign null to non-nullable type `{}`", type_name),
            "E0220",
        ),
        SemanticError::SpawnOnAsyncFunction { span, name } => (
            *span,
            format!("Cannot spawn async function '{}' — use await instead", name),
            "E0240",
        ),
        // ... etc
        _ => return Diagnostic::default(),
    };

    Diagnostic {
        range:    span_to_range(source, span),
        severity: Some(DiagnosticSeverity::ERROR),
        code:     Some(NumberOrString::String(code.into())),
        source:   Some("axle".into()),
        message,
        ..Default::default()
    }
}

/// Affiche un AxleType de manière lisible (pas "AxleType::Int32")
fn axle_type_name(ty: &axle_ast::AxleType) -> String {
    match ty {
        AxleType::Int        => "int".into(),
        AxleType::Long       => "long".into(),
        AxleType::Short      => "short".into(),
        AxleType::Float      => "float".into(),
        AxleType::Double     => "double".into(),
        AxleType::Boolean    => "boolean".into(),
        AxleType::Char       => "char".into(),
        AxleType::StringType => "string".into(),
        AxleType::Nullable(inner) => format!("{}?", axle_type_name(inner)),
        AxleType::Named { name, generic_args } if generic_args.is_empty() => name.clone(),
        AxleType::Named { name, generic_args } => format!(
            "{}<{}>", name,
            generic_args.iter().map(axle_type_name).collect::<Vec<_>>().join(", ")
        ),
        AxleType::Future(inner)      => format!("Future<{}>", axle_type_name(inner)),
        AxleType::AsyncFuture(inner) => format!("AsyncFuture<{}>", axle_type_name(inner)),
        AxleType::Pointer(inner)     => format!("ptr<{}>", axle_type_name(inner)),
        AxleType::Void               => "void".into(),
        _ => "unknown".into(),
    }
}
```

### Span → LSP Range

```rust
fn span_to_range(source: &str, span: axle_common::Span) -> Range {
    Range {
        start: offset_to_position(source, span.start as usize),
        end:   offset_to_position(source, span.end as usize),
    }
}

fn offset_to_position(source: &str, offset: usize) -> Position {
    let mut line = 0u32;
    let mut col  = 0u32;
    for (i, c) in source.char_indices() {
        if i >= offset { break; }
        if c == '\n' { line += 1; col = 0; }
        else { col += 1; }
    }
    Position { line, character: col }
}
```

### Debounce — analyser 300ms après la dernière frappe

```rust
use tokio::time::{sleep, Duration};
use std::sync::Arc;
use tokio::sync::Mutex;

impl AxleLanguageServer {
    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        let uri = params.text_document.uri.to_string();
        self.apply_changes(&uri, &params.content_changes);
        self.debounced_analyze(uri, Duration::from_millis(300)).await;
    }

    async fn debounced_analyze(&self, uri: String, delay: Duration) {
        sleep(delay).await;
        self.analyze_document(&uri).await;
    }
}
```

---

## 5. Auto-Complétion

### Sources de complétion

| Trigger | Type | Source |
|---------|------|--------|
| `obj.` | Champs + méthodes de l'objet | TypedProgram symbol table |
| `Type.` | Méthodes statiques | Symbol table |
| Début de mot | Variables, fonctions, types in-scope | Symbol table du scope courant |
| `import { ` | Exports des modules | Scanner des fichiers stdlib + projet |
| `@` | Annotations (@gpu, @override) | Liste fixe |
| `"std/` | Noms des modules stdlib | Liste fixe |

```rust
async fn completion(&self, params: CompletionParams) -> Result<Option<CompletionResponse>> {
    let uri    = params.text_document_position.text_document.uri.to_string();
    let pos    = params.text_document_position.position;
    let source = self.get_source(&uri);

    // Déterminer le contexte à la position du curseur
    let context = self.get_completion_context(&source, pos);

    let items = match context {
        // obj.CURSOR → champs + méthodes de obj
        CompletionContext::FieldAccess { object_type } => {
            self.complete_fields_and_methods(&object_type)
        }
        // Type.CURSOR → méthodes statiques
        CompletionContext::StaticAccess { type_name } => {
            self.complete_static_members(&type_name)
        }
        // import { CURSOR → exports disponibles
        CompletionContext::ImportNamed { module } => {
            self.complete_module_exports(&module)
        }
        // "std/CURSOR → modules stdlib
        CompletionContext::ImportPath => {
            stdlib_module_names().into_iter()
                .map(|name| CompletionItem {
                    label:  name.clone(),
                    kind:   Some(CompletionItemKind::MODULE),
                    detail: Some(format!("std/{}", name)),
                    ..Default::default()
                })
                .collect()
        }
        // Contexte général : variables + fonctions + types in-scope
        CompletionContext::General { scope_depth } => {
            self.complete_in_scope(&uri, pos)
        }
    };

    Ok(Some(CompletionResponse::Array(items)))
}

fn complete_fields_and_methods(&self, ty: &AxleType) -> Vec<CompletionItem> {
    // Chercher dans la symbol table le type et ses membres
    let type_name = match ty {
        AxleType::Named { name, .. } => name,
        AxleType::Nullable(inner) => return self.complete_fields_and_methods(inner),
        _ => return vec![],
    };

    let mut items = vec![];
    if let Some(sym) = self.lookup_type(type_name) {
        if let SymbolKind::Class { fields, methods, .. } = &sym.kind {
            for (field_name, field_type) in fields {
                items.push(CompletionItem {
                    label:  field_name.clone(),
                    kind:   Some(CompletionItemKind::FIELD),
                    detail: Some(axle_type_name(field_type)),
                    ..Default::default()
                });
            }
            for method_name in methods {
                items.push(CompletionItem {
                    label: method_name.clone(),
                    kind:  Some(CompletionItemKind::METHOD),
                    insert_text: Some(format!("{}($1)$0", method_name)),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
            }
        }
    }
    items
}
```

---

## 6. Go to Definition / References

### Go to Definition

```rust
async fn goto_definition(&self, params: GotoDefinitionParams) -> Result<Option<GotoDefinitionResponse>> {
    let uri    = params.text_document_position_params.text_document.uri.to_string();
    let pos    = params.text_document_position_params.position;
    let source = self.get_source(&uri);

    // Trouver l'identifiant sous le curseur
    let ident = self.identifier_at_position(&source, pos)?;

    // Chercher dans la symbol table
    if let Some(cache) = self.analysis_cache.get(&uri) {
        if let Some(typed) = &cache.typed {
            if let Some(decl_span) = typed.find_declaration(&ident) {
                return Ok(Some(GotoDefinitionResponse::Scalar(Location {
                    uri:   Url::parse(&uri).unwrap(),
                    range: span_to_range(&source, decl_span),
                })));
            }
        }
    }
    Ok(None)
}
```

### Find References

```rust
async fn references(&self, params: ReferenceParams) -> Result<Option<Vec<Location>>> {
    let uri    = params.text_document_position.text_document.uri.to_string();
    let pos    = params.text_document_position.position;
    let source = self.get_source(&uri);

    let ident = self.identifier_at_position(&source, pos)?;

    let mut locations = vec![];
    for doc_uri in self.documents.iter().map(|e| e.key().clone()) {
        if let Some(cache) = self.analysis_cache.get(&doc_uri) {
            if let Some(typed) = &cache.typed {
                let doc_source = self.get_source(&doc_uri);
                for usage_span in typed.find_usages(&ident) {
                    locations.push(Location {
                        uri:   Url::parse(&doc_uri).unwrap(),
                        range: span_to_range(&doc_source, usage_span),
                    });
                }
            }
        }
    }
    Ok(Some(locations))
}
```

---

## 7. Hover Information

```rust
async fn hover(&self, params: HoverParams) -> Result<Option<Hover>> {
    let uri    = params.text_document_position_params.text_document.uri.to_string();
    let pos    = params.text_document_position_params.position;
    let source = self.get_source(&uri);

    let ident = match self.identifier_at_position(&source, pos) {
        Some(i) => i,
        None    => return Ok(None),
    };

    if let Some(cache) = self.analysis_cache.get(&uri) {
        if let Some(typed) = &cache.typed {
            if let Some(sym) = typed.symbol_at_position(pos) {
                let content = format_hover_content(&sym);
                return Ok(Some(Hover {
                    contents: HoverContents::Markup(MarkupContent {
                        kind:  MarkupKind::Markdown,
                        value: content,
                    }),
                    range: None,
                }));
            }
        }
    }
    Ok(None)
}

fn format_hover_content(sym: &Symbol) -> String {
    match &sym.kind {
        SymbolKind::Variable => {
            format!("```axle\n{} {}\n```", axle_type_name(&sym.symbol_type), sym.name)
        }
        SymbolKind::Function { params, return_type, is_async, throws, .. } => {
            let prefix = if *is_async { "async " } else { "" };
            let param_str = params.iter()
                .map(|p| axle_type_name(p))
                .collect::<Vec<_>>().join(", ");
            let throws_str = if throws.is_empty() { String::new() }
                else { format!(" throws {}", throws.join(", ")) };
            format!("```axle\n{}{}({}){}:{}\n```",
                prefix, sym.name, param_str, throws_str,
                axle_type_name(return_type))
        }
        SymbolKind::Class { .. } => {
            format!("```axle\nclass {}\n```", sym.name)
        }
        _ => format!("```axle\n{}\n```", sym.name),
    }
}
```

---

## 8. Formatter (axle fmt)

### Crate `axle_fmt`

```rust
// crates/axle_fmt/src/lib.rs

pub fn format(source: &str) -> Result<String, Vec<FormatError>> {
    let tokens = axle_lexer::tokenize(source)?;
    let ast    = axle_parser::parse(tokens, source.to_string())?;
    let printer = PrettyPrinter::new(PrintConfig::default());
    Ok(printer.print(&ast))
}
```

### Règles de formatage

```axle
// ─── Indentation : 4 espaces ───
void foo() {
    if (condition) {
        doSomething();
    }
}

// ─── Espaces autour des opérateurs ───
int x = a + b;           // ✅
int y = a+b;             // ❌ → formatté en a + b

// ─── Pas d'espace avant ( ───
void foo()               // ✅
void foo ()              // ❌ → formatté en foo()

// ─── Espace après , ───
int add(int a, int b)    // ✅
int add(int a,int b)     // ❌ → formatté en a, b

// ─── Accolade ouvrante sur la même ligne ───
void foo() {             // ✅
void foo()               // ❌ → formatté sur la même ligne
{

// ─── Ligne vide entre les déclarations top-level ───
void foo() { }
                         // ← ligne vide ici
void bar() { }

// ─── Import groupés et triés ───
import { ArrayList } from "std/collections";
import { Thread, Mutex } from "std/thread";
// ↑ Imports std d'abord, par ordre alphabétique
// Puis imports locaux

// ─── Trailing semicolons toujours présents ───
int x = 42;             // ✅ (pas de modification)
```

### CLI

```bash
axle fmt main.axle             # Formate en place
axle fmt --check main.axle     # Exit 1 si non formaté, sans modifier
axle fmt src/                  # Formate récursivement
axle fmt --stdin               # Lit stdin, écrit sur stdout
```

---

## 9. Linter (axle lint)

### Règles

| ID | Sévérité | Description | Auto-fixable |
|----|----------|-------------|-------------|
| W001 | Warning | Variable déclarée mais jamais utilisée | ✅ (préfixer `_`) |
| W002 | Warning | Import non utilisé | ✅ (supprimer) |
| W003 | Warning | Variable locale qui masque une variable externe | ❌ |
| W004 | Warning | `catch (E e) {}` sans traitement | ❌ |
| W005 | Warning | Code mort après `return`/`throw`/`break` | ✅ (supprimer) |
| W006 | Warning | `malloc` sans `defer free` et pas d'auto-defer | ✅ (insérer defer) |
| W007 | Info | Variable `var` qui pourrait être `final` | ✅ (ajouter final) |
| W008 | Warning | Accès à `shared` var sans `synchronized` | ❌ |
| W009 | Info | `synchronized` sur une variable non-`shared` | ✅ (supprimer) |
| W010 | Warning | Branche `match` jamais atteinte | ❌ |
| W011 | Warning | `catch` de `Exception` trop générique | ❌ |

### Implémentation

```rust
pub fn lint(typed: &TypedProgram) -> Vec<LintWarning> {
    let mut warnings = vec![];

    // Chaque checker est un Visitor sur l'AST
    warnings.extend(UnusedVariableChecker::new().run(typed));
    warnings.extend(UnusedImportChecker::new().run(typed));
    warnings.extend(DeadCodeChecker::new().run(typed));
    warnings.extend(EmptyCatchChecker::new().run(typed));
    warnings.extend(MallocWithoutFreeChecker::new().run(typed));
    warnings.extend(SharedWithoutLockChecker::new().run(typed));
    warnings.extend(UnreachableMatchChecker::new().run(typed));

    warnings
}

pub struct LintWarning {
    pub id:       &'static str,
    pub message:  String,
    pub span:     Span,
    pub severity: LintSeverity,
    pub fix:      Option<AutoFix>,
}

pub struct AutoFix {
    pub description: String,
    pub edit:        TextEdit,
}
```

### CLI

```bash
axle lint main.axle            # Lint un fichier
axle lint src/                 # Lint récursivement
axle lint --fix main.axle      # Auto-fix les warnings fixables
axle lint --deny W003 main.axle # Traiter W003 comme erreur
axle lint --allow W007 main.axle # Ignorer W007
```

### Configuration dans axle.config.json

```json
{
    "lint": {
        "rules": {
            "W001": "warn",
            "W003": "off",
            "W006": "error",
            "W007": "info"
        }
    }
}
```

---

## 10. Plugin VSCode

### Structure

```
axle-vscode/
├── package.json
├── language-configuration.json
├── syntaxes/
│   └── axle.tmLanguage.json
└── src/
    └── extension.ts
```

### syntaxes/axle.tmLanguage.json

```json
{
    "scopeName": "source.axle",
    "fileTypes": ["axle"],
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
            "match": "\\b(void|class|struct|interface|enum|abstract|extends|implements|if|else|for|while|do|switch|case|match|default|return|break|continue|import|export|from|as|is|of|in|spawn|async|await|shared|atomic|volatile|synchronized|try|catch|finally|throw|throws|defer|malloc|free|new|this|super|null|true|false|constructor|static|public|private|protected|final|const|inline|extern|override|gpu_enqueue)\\b",
            "name": "keyword.control.axle"
        },
        "types": {
            "match": "\\b(int|long|short|float|double|boolean|char|string)\\b",
            "name": "support.type.axle"
        },
        "strings": {
            "begin": "\"",
            "end": "\"",
            "name": "string.quoted.double.axle",
            "patterns": [
                { "match": "\\\\.", "name": "constant.character.escape.axle" },
                {
                    "begin": "\\$\\{",
                    "end": "\\}",
                    "name": "meta.interpolation.axle",
                    "patterns": [{ "include": "$self" }]
                }
            ]
        },
        "numbers": {
            "match": "\\b(0[xX][0-9a-fA-F_]+|0[bB][01_]+|[0-9][0-9_]*(\\.[0-9_]+)?([eE][+-]?[0-9]+)?[Ll]?)\\b",
            "name": "constant.numeric.axle"
        },
        "annotations": {
            "match": "@[a-zA-Z_][a-zA-Z0-9_]*",
            "name": "entity.name.function.decorator.axle"
        },
        "operators": {
            "match": "(\\+\\+|--|\\+=|-=|\\*=|/=|==|!=|<=|>=|&&|\\|\\||->|\\?\\.|\\.\\.)",
            "name": "keyword.operator.axle"
        },
        "comments": {
            "patterns": [
                { "match": "///.*$",  "name": "comment.line.documentation.axle" },
                { "match": "//.*$",   "name": "comment.line.double-slash.axle" },
                { "begin": "/\\*", "end": "\\*/", "name": "comment.block.axle" }
            ]
        }
    }
}
```

**Note** : `fileTypes: ["axle"]` — l'extension est `.axle`, jamais `.nx`.

### language-configuration.json

```json
{
    "comments": {
        "lineComment": "//",
        "blockComment": ["/*", "*/"]
    },
    "brackets": [
        ["{", "}"], ["[", "]"], ["(", ")"], ["<", ">"]
    ],
    "autoClosingPairs": [
        { "open": "{", "close": "}" },
        { "open": "[", "close": "]" },
        { "open": "(", "close": ")" },
        { "open": "\"", "close": "\"" },
        { "open": "'",  "close": "'" },
        { "open": "<",  "close": ">", "notIn": ["string"] }
    ],
    "surroundingPairs": [
        ["{", "}"], ["[", "]"], ["(", ")"], ["\"", "\""], ["'", "'"]
    ],
    "indentationRules": {
        "increaseIndentPattern": "\\{\\s*$",
        "decreaseIndentPattern": "^\\s*\\}"
    },
    "onEnterRules": [
        {
            "beforeText": "^\\s*///",
            "action": { "indent": "none", "appendText": "/// " }
        }
    ]
}
```

### src/extension.ts

```typescript
import * as vscode from 'vscode';
import {
    LanguageClient,
    LanguageClientOptions,
    ServerOptions,
    TransportKind,
} from 'vscode-languageclient/node';

let client: LanguageClient;

export function activate(context: vscode.ExtensionContext) {
    const serverPath = context.asAbsolutePath('axle-lsp');

    const serverOptions: ServerOptions = {
        command: serverPath,
        args:    [],
        transport: TransportKind.stdio,
    };

    const clientOptions: LanguageClientOptions = {
        documentSelector: [{ scheme: 'file', language: 'axle' }],
        synchronize: {
            fileEvents: vscode.workspace.createFileSystemWatcher('**/*.axle'),
        },
    };

    client = new LanguageClient('axle-lsp', 'Axle Language Server', serverOptions, clientOptions);

    // Commandes additionnelles
    context.subscriptions.push(
        vscode.commands.registerCommand('axle.build', () => {
            const terminal = vscode.window.createTerminal('Axle Build');
            const file = vscode.window.activeTextEditor?.document.fileName;
            if (file) terminal.sendText(`axle build ${file}`);
        }),
        vscode.commands.registerCommand('axle.run', () => {
            const terminal = vscode.window.createTerminal('Axle Run');
            const file = vscode.window.activeTextEditor?.document.fileName;
            if (file) terminal.sendText(`axle run ${file}`);
        }),
        vscode.commands.registerCommand('axle.fmt', () => {
            const file = vscode.window.activeTextEditor?.document.fileName;
            if (file) vscode.workspace.openTextDocument(file).then(doc => {
                vscode.commands.executeCommand('editor.action.formatDocument');
            });
        }),
    );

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
    "name": "axle-lang",
    "displayName": "Axle Language",
    "description": "Axle programming language — syntax highlighting, LSP, build commands",
    "version": "0.1.0",
    "engines": { "vscode": "^1.85.0" },
    "categories": ["Programming Languages"],
    "activationEvents": ["onLanguage:axle"],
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
        "commands": [
            { "command": "axle.build", "title": "Axle: Build" },
            { "command": "axle.run",   "title": "Axle: Run" },
            { "command": "axle.fmt",   "title": "Axle: Format File" }
        ],
        "keybindings": [
            { "command": "axle.run", "key": "ctrl+f5", "when": "editorLangId == axle" }
        ]
    }
}
```

---

## 11. Plugin JetBrains

```
axle-jetbrains/
├── plugin.xml
├── src/
│   └── AxleLspServerDescriptor.kt
└── resources/
    └── textmate/
        └── axle.tmLanguage.json   # Même que VSCode
```

```kotlin
// AxleLspServerDescriptor.kt
import com.intellij.openapi.project.Project
import com.intellij.openapi.vfs.VirtualFile
import com.intellij.platform.lsp.api.ProjectWideLspServerDescriptor

class AxleLspServerDescriptor(project: Project) : ProjectWideLspServerDescriptor(project, "Axle") {
    override fun createCommandLine(): GeneralCommandLine =
        GeneralCommandLine("axle-lsp")

    override fun isSupportedFile(file: VirtualFile): Boolean =
        file.extension == "axle"
}
```

```xml
<!-- plugin.xml -->
<idea-plugin>
    <id>com.axle-lang</id>
    <name>Axle Language</name>
    <extensions defaultExtensionNs="com.intellij.platform.lsp">
        <lspServerSupportProvider
            implementation="AxleLspSupportProvider"
            language="Axle"/>
    </extensions>
    <extensions defaultExtensionNs="org.jetbrains.plugins.textmate">
        <bundle path="resources/textmate"/>
    </extensions>
</idea-plugin>
```

---

## 12. Critères de Validation

- [ ] `axle-lsp` démarre et répond au handshake LSP via stdio
- [ ] Diagnostics : erreur de type affichée dans VSCode/Neovim < 500ms après la frappe
- [ ] Diagnostics : `int x = null;` → E0220 souligné en rouge
- [ ] Diagnostics : `spawn asyncFn()` → E0240 souligné en rouge
- [ ] Auto-complétion : `user.` liste les champs et méthodes de `User`
- [ ] Auto-complétion : `import { ` liste les exports de la stdlib
- [ ] Go to Definition : Ctrl+Click sur une fonction → saute à la déclaration
- [ ] Hover : survol d'une variable affiche son type Axle (`int`, `User?`, etc.)
- [ ] Formatter : `axle fmt file.axle` produit un output déterministe (idempotent)
- [ ] Linter : W001 (unused var) et W006 (malloc sans free) détectés
- [ ] Plugin VSCode : syntax highlighting correct pour les keywords et types Axle
- [ ] Plugin VSCode : extension `.axle` reconnue (pas `.nx` ou autre)
- [ ] Performance : analyse d'un fichier 1000 lignes en < 200ms
- [ ] Robustesse : le LSP ne crashe pas sur un fichier avec des erreurs de syntaxe
