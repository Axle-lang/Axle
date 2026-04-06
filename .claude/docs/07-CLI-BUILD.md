# 07 — CLI & SYSTÈME DE BUILD (axle_cli)

> **Destinataire** : Agent Claude Code
> **Objectif** : Binaire principal `axle` avec toutes les sous-commandes, pipeline de build end-to-end.
> **Prérequis** : Tous les modules compilateur (01-06) + axle_emit
> **Crate** : `crates/axle_cli/`
> **Layer** : L4 — Interface
> **Estimation** : 1-2 semaines

---

## SOMMAIRE

1. [Commandes CLI](#1-commandes-cli)
2. [Pipeline de build end-to-end](#2-pipeline-de-build)
3. [axle_emit (L3)](#3-axle_emit)
4. [Messages d'erreur (ariadne)](#4-messages-derreur)
5. [Configuration (axle.config.json)](#5-configuration)
6. [Gestion des imports](#6-gestion-des-imports)
7. [Critères de validation](#7-critères-de-validation)

---

## 1. Commandes CLI

```bash
axle build <input.axle> [options]   # Compiler vers un binaire
axle run   <input.axle> [options]   # Compiler et exécuter
axle check <input.axle>             # Vérifier sans produire de binaire
axle fmt   <path>                   # Formater le code
axle lint  <path>                   # Linter
axle init  <project-name>           # Initialiser un nouveau projet
axle version                        # Afficher la version du compilateur
axle help                           # Aide
```

**Note** : Tous les fichiers source ont l'extension `.axle`.

### Définition Clap

```rust
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "axle", version, about = "The Axle programming language compiler")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,

    /// Verbosité accrue (affiche les temps de chaque phase)
    #[arg(short, long, global = true)]
    pub verbose: bool,

    /// Désactiver les couleurs dans les messages d'erreur
    #[arg(long, global = true)]
    pub no_color: bool,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Compile un fichier source Axle (.axle) vers un binaire natif
    Build {
        /// Fichier source d'entrée (.axle)
        input: String,

        /// Nom du binaire de sortie
        #[arg(short, long, default_value = "a.out")]
        output: String,

        /// Activer les optimisations LLVM (O2)
        #[arg(long)]
        optimize: bool,

        /// Inclure les informations de débogage (DWARF)
        #[arg(long)]
        debug: bool,

        /// Triple cible (ex: x86_64-unknown-linux-gnu)
        #[arg(long)]
        target: Option<String>,
    },

    /// Compiler et exécuter immédiatement
    Run {
        /// Fichier source d'entrée (.axle)
        input: String,

        /// Arguments passés au programme
        #[arg(trailing_var_arg = true)]
        args: Vec<String>,
    },

    /// Vérifier les erreurs sans produire de binaire (type check + safety)
    Check {
        input: String,
    },

    /// Formater le code source
    Fmt {
        path: String,
        /// Mode vérification (exit 1 si non formaté, sans modifier)
        #[arg(long)]
        check: bool,
    },

    /// Linter
    Lint {
        path: String,
        /// Corriger automatiquement les problèmes sûrs
        #[arg(long)]
        fix: bool,
    },

    /// Initialiser un nouveau projet Axle
    Init {
        name: String,
    },
}
```

---

## 2. Pipeline de Build End-to-End

### Flux complet

```rust
pub struct BuildOptions {
    pub optimize:    bool,
    pub debug:       bool,
    pub target:      Option<String>,
    pub verbose:     bool,
}

pub fn build(input: &str, output: &str, options: &BuildOptions)
    -> Result<(), Vec<CompileError>>
{
    let timer = std::time::Instant::now();

    // ─── 1. Vérifier l'extension du fichier ───
    if !input.ends_with(".axle") {
        return Err(vec![CompileError::invalid_extension(input)]);
    }

    // ─── 2. Lire le fichier source ───
    let source = std::fs::read_to_string(input)
        .map_err(|e| vec![CompileError::io(input, &e.to_string())])?;

    // ─── 3. Résoudre les imports récursivement ───
    let sources = resolve_imports(input, &source)?;
    if options.verbose {
        eprintln!("[import] {} files resolved", sources.len());
    }

    // ─── 4. Lexer chaque fichier ───
    let mut all_tokens = Vec::new();
    for (path, src) in &sources {
        let t0 = std::time::Instant::now();
        let tokens = axle_lexer::tokenize(src)
            .map_err(|errs| errs.into_iter()
                .map(|e| CompileError::lex(e.with_file(path)))
                .collect::<Vec<_>>())?;
        if options.verbose {
            eprintln!("[lex] {} tokens in {:?}", tokens.len(), t0.elapsed());
        }
        all_tokens.push((path.clone(), tokens));
    }

    // ─── 5. Parser chaque fichier ───
    let mut all_asts = Vec::new();
    for (path, tokens) in &all_tokens {
        let t0 = std::time::Instant::now();
        let ast = axle_parser::parse(tokens.clone(), sources[path].clone())
            .map_err(|errs| errs.into_iter()
                .map(|e| CompileError::parse(e.with_file(path)))
                .collect::<Vec<_>>())?;
        if options.verbose {
            eprintln!("[parse] {} decls in {:?}", ast.declarations.len(), t0.elapsed());
        }
        all_asts.push((path.clone(), ast));
    }

    // ─── 6. Charger et pré-parser la stdlib ───
    let stdlib_decls = load_stdlib_declarations()?;

    // ─── 7. Merge tous les ASTs en un programme unique ───
    let program = merge_programs(all_asts)?;

    // ─── 8. Analyse sémantique ───
    let t0 = std::time::Instant::now();
    let typed_program = axle_sema::analyze(&program, &stdlib_decls)
        .map_err(|errs| errs.into_iter()
            .map(CompileError::sema)
            .collect::<Vec<_>>())?;
    if options.verbose { eprintln!("[sema] {:?}", t0.elapsed()); }

    // ─── 9. Safety analysis ───
    let t0 = std::time::Instant::now();
    let safe_program = axle_safety::analyze(&typed_program)
        .map_err(|errs| errs.into_iter()
            .map(CompileError::safety)
            .collect::<Vec<_>>())?;
    if options.verbose { eprintln!("[safety] {:?}", t0.elapsed()); }

    // ─── 10. Codegen LLVM IR ───
    let t0 = std::time::Instant::now();
    let module = axle_codegen::generate(&safe_program, input)
        .map_err(|e| vec![CompileError::codegen(&e.to_string())])?;
    if options.verbose { eprintln!("[codegen] {:?}", t0.elapsed()); }

    // ─── 11. Emit binaire (via axle_emit) ───
    let emit_opts = axle_emit::EmitOptions {
        optimize: options.optimize,
        debug:    options.debug,
        target:   options.target.clone(),
    };
    axle_emit::ir_to_binary(&module, std::path::Path::new(output), &emit_opts)
        .map_err(|e| vec![CompileError::emit(&e.to_string())])?;

    let elapsed = timer.elapsed();
    println!("{}  Compiled {} → {} in {:.1}ms",
        "✓".green().bold(),
        input, output,
        elapsed.as_secs_f64() * 1000.0
    );

    Ok(())
}
```

### Run = Build + Execute

```rust
pub fn run(input: &str, args: &[String]) -> Result<i32, Vec<CompileError>> {
    let tmp_dir    = std::env::temp_dir();
    let tmp_binary = tmp_dir.join("axle_run_tmp");
    let tmp_path   = tmp_binary.to_str().unwrap();

    build(input, tmp_path, &BuildOptions::default())?;

    let status = std::process::Command::new(tmp_path)
        .args(args)
        .status()
        .map_err(|e| vec![CompileError::io(tmp_path, &e.to_string())])?;

    std::fs::remove_file(tmp_path).ok();
    Ok(status.code().unwrap_or(1))
}
```

### Chargement de la stdlib

```rust
/// Charge et pré-parse les déclarations de la stdlib.
/// Appelé par axle_cli AVANT axle_sema (jamais par axle_sema lui-même).
fn load_stdlib_declarations() -> Result<Vec<Declaration>, Vec<CompileError>> {
    let stdlib_dir = get_stdlib_dir();
    let mut decls = Vec::new();

    for entry in std::fs::read_dir(&stdlib_dir)
        .map_err(|e| vec![CompileError::io(&stdlib_dir, &e.to_string())])?
    {
        let path = entry.map_err(|e| vec![CompileError::io(&stdlib_dir, &e.to_string())])?.path();
        if path.extension().and_then(|e| e.to_str()) == Some("axle") {
            let source = std::fs::read_to_string(&path)
                .map_err(|e| vec![CompileError::io(path.to_str().unwrap(), &e.to_string())])?;
            let tokens = axle_lexer::tokenize(&source)
                .map_err(|errs| errs.into_iter().map(|e| CompileError::lex(e)).collect::<Vec<_>>())?;
            let program = axle_parser::parse(tokens, source)
                .map_err(|errs| errs.into_iter().map(|e| CompileError::parse(e)).collect::<Vec<_>>())?;
            decls.extend(program.declarations);
        }
    }

    Ok(decls)
}

fn get_stdlib_dir() -> String {
    // Chercher dans cet ordre :
    // 1. Variable d'environnement AXLE_STDLIB_DIR
    // 2. Dossier relatif au binaire axle : ../stdlib/std/
    // 3. /usr/local/lib/axle/stdlib/
    std::env::var("AXLE_STDLIB_DIR")
        .unwrap_or_else(|_| {
            let exe = std::env::current_exe().unwrap();
            exe.parent().unwrap()
               .join("../stdlib/std")
               .to_string_lossy()
               .into_owned()
        })
}
```

---

## 3. axle_emit (L3)

**Règle R-05** : La compilation IR → binaire doit être dans `axle_emit` (L3), jamais dans `axle_cli`.

```rust
//! Layer: L3 — Generation
//! Crate axle_emit — LLVM IR → objet → binaire natif.
//!
//! Depends on: inkwell, axle_common

use inkwell::module::Module;
use std::path::Path;

pub struct EmitOptions {
    pub optimize: bool,
    pub debug:    bool,
    pub target:   Option<String>,
}

/// Compile un module LLVM IR en binaire natif.
///
/// Étapes :
/// 1. Vérifier le module LLVM
/// 2. Appliquer les optimisations si demandé (PassManager)
/// 3. Émettre le fichier objet (.o)
/// 4. Linker avec lld/cc pour produire le binaire final
/// 5. Supprimer le fichier .o temporaire
pub fn ir_to_binary(
    module: &Module,
    output: &Path,
    options: &EmitOptions,
) -> Result<(), EmitError> {
    // ─── 1. Vérification ───
    module.verify().map_err(|e| EmitError::InvalidModule(e.to_string()))?;

    // ─── 2. Optimisations ───
    if options.optimize {
        let pm = PassManager::create(());
        pm.add_instruction_combining_pass();
        pm.add_reassociate_pass();
        pm.add_gvn_pass();
        pm.add_cfg_simplification_pass();
        pm.add_basic_alias_analysis_pass();
        pm.add_promote_memory_to_register_pass();
        pm.run_on(module);
    }

    // ─── 3. Fichier objet ───
    let triple = options.target
        .as_deref()
        .map(TargetTriple::create)
        .unwrap_or_else(TargetMachine::get_default_triple);

    Target::initialize_all(&InitializationConfig::default());
    let target = Target::from_triple(&triple)
        .map_err(|e| EmitError::TargetError(e.to_string()))?;
    let machine = target.create_target_machine(
        &triple, "generic", "",
        if options.optimize { OptimizationLevel::Default } else { OptimizationLevel::None },
        RelocMode::Default,
        CodeModel::Default,
    ).ok_or(EmitError::TargetMachineError)?;

    let obj_path = output.with_extension("o");
    machine.write_to_file(module, FileType::Object, &obj_path)
        .map_err(|e| EmitError::ObjectEmit(e.to_string()))?;

    // ─── 4. Linking ───
    let runtime_lib = get_runtime_lib_path();
    let status = std::process::Command::new("cc")
        .args([
            obj_path.to_str().unwrap(),
            "-o", output.to_str().unwrap(),
            &runtime_lib,
            "-lpthread",
            "-lm",
            "-ldl",
        ])
        .status()
        .map_err(|e| EmitError::LinkerNotFound(e.to_string()))?;

    if !status.success() {
        return Err(EmitError::LinkFailed);
    }

    // ─── 5. Nettoyage ───
    std::fs::remove_file(&obj_path).ok();

    Ok(())
}

fn get_runtime_lib_path() -> String {
    std::env::var("AXLE_RUNTIME_LIB")
        .unwrap_or_else(|_| {
            let exe = std::env::current_exe().unwrap();
            exe.parent().unwrap()
               .join("../lib/libaxle_runtime.a")
               .to_string_lossy()
               .into_owned()
        })
}
```

---

## 4. Messages d'Erreur (ariadne)

```rust
use ariadne::{Report, ReportKind, Label, Source, Color, Fmt};

pub fn print_error(error: &CompileError, sources: &HashMap<String, String>) {
    let file   = &error.file;
    let source = &sources[file];

    Report::build(ReportKind::Error, file, error.span.start as usize)
        .with_code(format!("E{:04}", error.code))
        .with_message(&error.message)
        .with_label(
            Label::new((file, error.span.start as usize..error.span.end as usize))
                .with_message(&error.detail)
                .with_color(Color::Red),
        )
        .with_help(error.hint.as_deref().unwrap_or(""))
        .finish()
        .print((file, Source::from(source)))
        .unwrap();
}

pub fn print_warning(warning: &CompileError, sources: &HashMap<String, String>) {
    let file   = &warning.file;
    let source = &sources[file];

    Report::build(ReportKind::Warning, file, warning.span.start as usize)
        .with_code(format!("W{:04}", warning.code))
        .with_message(&warning.message)
        .with_label(
            Label::new((file, warning.span.start as usize..warning.span.end as usize))
                .with_message(&warning.detail)
                .with_color(Color::Yellow),
        )
        .finish()
        .print((file, Source::from(source)))
        .unwrap();
}
```

### Exemples de messages

```
error[E0210]: Type mismatch
  ┌─ src/main.axle:12:5
  │
12│     int x = "hello";
  │             ^^^^^^^ Expected int, found string
  │
  = help: Use an integer literal: int x = 42;

error[E0260]: Unhandled exception
  ┌─ src/main.axle:25:5
  │
25│     string content = readFile("data.txt");
  │                      ^^^^^^^^^^^^^^^^^^^ Function throws IOException
  │
  = help: Either wrap in try/catch or add 'throws IOException' to this function

error[E0240]: Cannot spawn an async function
  ┌─ src/main.axle:18:5
  │
18│     Future<string> f = spawn fetchData(url);
  │                        ^^^^^^^^^^^^^^^^^^^^ 'fetchData' is async (use await instead)
  │
  = help: async functions must be called with 'await', not 'spawn'

warning[W0001]: Unused variable
  ┌─ src/main.axle:8:9
  │
 8│     int unused = 42;
  │         ^^^^^^ Variable 'unused' is never used
  │
  = help: Prefix with _ to suppress warning: int _unused = 42;
```

### Catalogue des codes d'erreur

```rust
// Lex
E0001  Unexpected character
E0002  Unterminated string literal
E0003  Invalid number literal

// Parse
E0100  Unexpected token
E0101  Expected semicolon
E0102  Expected closing bracket
E0103  Expected type annotation
E0104  int? is not valid (primitives cannot be nullable)
E0105  Missing function return type

// Sema
E0200  Undefined variable
E0201  Undefined function
E0202  Undefined type
E0203  Duplicate declaration
E0210  Type mismatch
E0211  Wrong number of arguments
E0214  Unknown field
E0215  Return type mismatch
E0220  null assigned to non-nullable type
E0221  Nullable accessed without null check
E0230  Assignment to final variable
E0231  Assignment to const variable
E0240  spawn on async function
E0241  await in sync function
E0243  await on Future<T> (use .get())
E0244  .get() on AsyncFuture<T> (use await)
E0260  Unhandled checked exception

// Safety
E0300  Use after free
E0301  Double free
E0302  Null pointer dereference
E0303  Data race (shared without lock)
E0304  Array index out of bounds

// Warnings
W0001  Unused variable
W0002  Unused import
W0003  Shadowed variable
W0004  Empty catch block
W0005  Dead code after return/throw
W0006  malloc without defer or free
```

---

## 5. Configuration

### axle.config.json

```json
{
    "name": "my-project",
    "version": "1.0.0",
    "entry": "src/main.axle",
    "output": "build/app",
    "optimize": false,
    "debug": true,
    "target": "native",
    "dependencies": {},
    "format": {
        "indent_size": 4,
        "max_line_width": 100,
        "trailing_comma": true
    },
    "lint": {
        "rules": {
            "W0001": "warn",
            "W0003": "off",
            "W0006": "error"
        }
    }
}
```

---

## 6. Gestion des Imports

### Syntaxe (JavaScript / Java hybrid)

```axle
// Import named (JavaScript-style, résolution de chemin Java-style)
import { ArrayList, HashMap } from "std/collections";
import { Thread, Mutex, Channel } from "std/thread";
import { HttpServer, Request, Response } from "std/http";

// Import avec alias
import { Thread as T } from "std/thread";

// Import relatif (depuis le même répertoire)
import { User, Role } from "./models";
import { processData } from "../utils/transform";

// Import de bibliothèque dynamique (FFI)
import { nativeFunction } from "./libcustom.so";
```

### Résolution des chemins

```rust
pub fn resolve_import_path(current_file: &str, import_source: &str) -> String {
    match import_source {
        // Stdlib : "std/collections" → <axle_install>/stdlib/std/collections.axle
        s if s.starts_with("std/") => {
            format!("{}/{}.axle", get_stdlib_dir(), s)
        }
        // Relatif : "./module" ou "../utils/x"
        s if s.starts_with("./") || s.starts_with("../") => {
            let dir = std::path::Path::new(current_file).parent().unwrap();
            let resolved = dir.join(s);
            format!("{}.axle", resolved.display())
        }
        // Bibliothèque dynamique : pas de résolution source
        s if s.ends_with(".so") || s.ends_with(".dll") || s.ends_with(".dylib") => {
            s.to_string()
        }
        // Module nommé : chercher dans node_modules style ou config
        _ => {
            format!("modules/{}.axle", import_source)
        }
    }
}
```

### Résolution récursive avec détection de cycles

```rust
pub fn resolve_imports(
    entry: &str,
    source: &str,
) -> Result<IndexMap<String, String>, Vec<CompileError>> {
    let mut resolved: IndexMap<String, String> = IndexMap::new(); // Ordre préservé
    let mut stack: Vec<(String, String)> = vec![(entry.to_string(), source.to_string())];
    let mut visited: HashSet<String> = HashSet::new();
    let mut in_progress: HashSet<String> = HashSet::new(); // Détection de cycles

    while let Some((path, src)) = stack.pop() {
        if visited.contains(&path) { continue; }

        // Détection de cycle
        if in_progress.contains(&path) {
            return Err(vec![CompileError::circular_import(&path)]);
        }
        in_progress.insert(path.clone());

        // Extraire les imports du fichier (sans parser l'AST complet)
        let imports = extract_imports_fast(&src);

        for import in &imports {
            let resolved_path = resolve_import_path(&path, &import.source);

            // Ignorer les .so (linkés séparément)
            if resolved_path.ends_with(".so") || resolved_path.ends_with(".dll") {
                continue;
            }

            if !visited.contains(&resolved_path) {
                let import_src = std::fs::read_to_string(&resolved_path)
                    .map_err(|_| vec![CompileError::import_not_found(
                        &path, &import.source, &resolved_path
                    )])?;
                stack.push((resolved_path, import_src));
            }
        }

        in_progress.remove(&path);
        visited.insert(path.clone());
        resolved.insert(path, src);
    }

    Ok(resolved)
}

/// Extraction rapide des imports sans parser l'AST complet.
/// Lex les tokens et cherche le pattern import { ... } from "...";
fn extract_imports_fast(source: &str) -> Vec<RawImport> {
    let tokens = match axle_lexer::tokenize(source) {
        Ok(t) => t,
        Err(_) => return vec![], // En cas d'erreur lex, on ignore
    };

    let mut imports = Vec::new();
    let mut i = 0;

    while i < tokens.len() {
        if tokens[i].token == Token::Import {
            // Chercher le "from" et le StringLiteral qui suit
            let start = i;
            while i < tokens.len() {
                if tokens[i].token == Token::From {
                    i += 1;
                    if let Token::StringLiteral(s) = &tokens[i].token {
                        imports.push(RawImport { source: s.clone() });
                    }
                    break;
                }
                i += 1;
            }
        }
        i += 1;
    }

    imports
}

struct RawImport { source: String }
```

### Merge des ASTs

```rust
pub fn merge_programs(asts: Vec<(String, Program)>) -> Result<Program, Vec<CompileError>> {
    let mut all_decls  = Vec::new();
    let mut exported:  HashMap<String, String> = HashMap::new(); // name → file

    for (file, program) in asts {
        for decl in program.declarations {
            if decl.is_export {
                if let Some(name) = exported_name(&decl) {
                    if let Some(existing) = exported.get(&name) {
                        return Err(vec![CompileError::duplicate_export(
                            &name, existing, &file,
                        )]);
                    }
                    exported.insert(name, file.clone());
                }
            }
            all_decls.push(decl);
        }
    }

    Ok(Program { declarations: all_decls, span: Span::dummy() })
}

fn exported_name(decl: &Declaration) -> Option<String> {
    match &decl.kind {
        DeclarationKind::Function(f) => Some(f.name.clone()),
        DeclarationKind::Class(c)    => Some(c.name.clone()),
        DeclarationKind::Struct(s)   => Some(s.name.clone()),
        DeclarationKind::Variable(v) => Some(v.name.clone()),
        _ => None,
    }
}
```

---

## 7. Critères de Validation

- [ ] `axle build hello.axle -o hello` produit un binaire exécutable
- [ ] `axle run hello.axle` compile et exécute immédiatement
- [ ] `axle check main.axle` vérifie sans produire de binaire
- [ ] `axle fmt main.axle` formate le fichier en place
- [ ] `axle lint main.axle` détecte les variables non utilisées
- [ ] `axle init my-project` crée un dossier avec `main.axle` + `axle.config.json`
- [ ] Les fichiers source sans extension `.axle` → erreur E0XXX claire
- [ ] Les messages d'erreur affichent le contexte source avec couleurs (ariadne)
- [ ] La stdlib est chargée par axle_cli (pas par axle_sema)
- [ ] Les imports `"std/..."` → résolus vers `stdlib/std/*.axle`
- [ ] Les imports relatifs `"./module"` → résolus correctement
- [ ] La compilation multi-fichiers fonctionne (imports croisés)
- [ ] La détection de cycles dans les imports produit une erreur claire
- [ ] `axle_emit` est un crate L3 séparé (jamais de subprocess dans axle_cli)
- [ ] `axle build --optimize` produit un binaire optimisé (LLVM O2)
- [ ] Temps de compilation : hello world < 500ms, 1000 lignes < 2s

**Prochaine étape** → [specs/08-STDLIB.md](specs/08-STDLIB.md)
