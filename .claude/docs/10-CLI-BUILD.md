# 10 — CLI & SYSTÈME DE BUILD (nexus_cli)

> **Destinataire** : Agent Claude Code
> **Objectif** : Implémenter le binaire principal `nexus` avec toutes les sous-commandes, la gestion des erreurs utilisateur, et le pipeline de build end-to-end.
> **Prérequis** : Tous les modules compilateur (01-08)
> **Crate** : `crates/nexus_cli/`
> **Estimation** : 1-2 semaines

---

## SOMMAIRE

1. [Commandes CLI](#1-commandes-cli)
2. [Pipeline de build end-to-end](#2-pipeline-de-build)
3. [Messages d'erreur](#3-messages-derreur)
4. [Configuration (nexus.config.json)](#4-configuration)
5. [Gestion des modules et imports](#5-gestion-des-modules)
6. [Compilation multi-fichiers](#6-compilation-multi-fichiers)
7. [Critères de validation](#7-critères-de-validation)

---

## 1. Commandes CLI

```bash
nexus build <input.nx> [options]     # Compiler vers un binaire
nexus run <input.nx> [options]       # Compiler et exécuter
nexus fmt <path> [options]           # Formater le code
nexus lint <path> [options]          # Linter
nexus check <input.nx>               # Vérifier sans compiler (type check + safety)
nexus init <project-name>            # Initialiser un nouveau projet
nexus version                        # Afficher la version
nexus help                           # Aide
```

### Clap definition

```rust
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "nexus", version, about = "The Nexus programming language")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,

    /// Verbose output
    #[arg(short, long, global = true)]
    pub verbose: bool,

    /// No color output
    #[arg(long, global = true)]
    pub no_color: bool,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Compile a Nexus source file to a native binary
    Build {
        /// Input source file (.nx)
        input: String,

        /// Output binary name
        #[arg(short, long, default_value = "a.out")]
        output: String,

        /// Enable LLVM optimizations (O2)
        #[arg(long)]
        optimize: bool,

        /// Include debug information (DWARF)
        #[arg(long)]
        debug: bool,

        /// Target triple (ex: x86_64-unknown-linux-gnu)
        #[arg(long)]
        target: Option<String>,

        /// Static linking (include runtime in binary)
        #[arg(long, default_value_t = true)]
        static_link: bool,
    },

    /// Compile and run immediately
    Run {
        /// Input source file (.nx)
        input: String,

        /// Arguments passed to the program
        #[arg(trailing_var_arg = true)]
        args: Vec<String>,
    },

    /// Check for errors without producing a binary
    Check {
        /// Input source file (.nx)
        input: String,
    },

    /// Format source code
    Fmt {
        /// File or directory to format
        path: String,

        /// Check mode (don't modify, exit 1 if not formatted)
        #[arg(long)]
        check: bool,
    },

    /// Run the linter
    Lint {
        /// File or directory to lint
        path: String,

        /// Auto-fix fixable warnings
        #[arg(long)]
        fix: bool,
    },

    /// Initialize a new Nexus project
    Init {
        /// Project name
        name: String,
    },
}
```

---

## 2. Pipeline de Build End-to-End

### Flux complet

```rust
pub fn build(input: &str, output: &str, options: &BuildOptions) -> Result<(), Vec<CompileError>> {
    let timer = std::time::Instant::now();

    // 1. Lire le fichier source
    let source = std::fs::read_to_string(input)
        .map_err(|e| vec![CompileError::io(input, &e.to_string())])?;

    // 2. Résoudre les imports (multi-fichiers)
    let sources = resolve_imports(input, &source)?;

    // 3. Lex chaque fichier
    let mut all_tokens = Vec::new();
    for (path, src) in &sources {
        let tokens = nexus_lexer::tokenize(src)
            .map_err(|errs| errs.into_iter().map(|e| e.with_file(path)).collect::<Vec<_>>())?;
        all_tokens.push((path.clone(), tokens));
    }

    // 4. Parse chaque fichier
    let mut all_asts = Vec::new();
    for (path, tokens) in &all_tokens {
        let ast = nexus_parser::parse(tokens.clone(), &sources[path])
            .map_err(|errs| errs.into_iter().map(|e| e.with_file(path)).collect::<Vec<_>>())?;
        all_asts.push((path.clone(), ast));
    }

    // 5. Merge les ASTs en un programme unique
    let program = merge_programs(all_asts)?;

    // 6. Analyse sémantique
    let (typed_program, sema_errors) = nexus_sema::analyze(&program);
    if !sema_errors.is_empty() {
        return Err(sema_errors);
    }

    // 7. Safety analysis
    let safety_errors = nexus_safety::analyze(&typed_program);
    let (errors, warnings): (Vec<_>, Vec<_>) = safety_errors.into_iter()
        .partition(|e| e.severity == Severity::Error);
    
    // Afficher les warnings
    for warn in &warnings {
        print_warning(warn, &sources);
    }
    
    if !errors.is_empty() {
        return Err(errors);
    }

    // 8. Codegen LLVM IR
    let llvm_module = nexus_codegen::generate(&typed_program, options)?;

    // 9. Optimisation LLVM
    if options.optimize {
        nexus_codegen::optimize(&llvm_module, OptLevel::O2)?;
    }

    // 10. Écriture du binaire
    nexus_codegen::emit_binary(&llvm_module, output, options)?;

    // 11. Linker (lier le runtime)
    link_binary(output, options)?;

    let elapsed = timer.elapsed();
    println!(
        "{}  Compiled {} → {} in {:.1}ms",
        "✓".green().bold(),
        input, output, elapsed.as_secs_f64() * 1000.0
    );

    Ok(())
}
```

### Run = Build + Execute

```rust
pub fn run(input: &str, args: &[String]) -> Result<i32, Vec<CompileError>> {
    let tmp_dir = std::env::temp_dir();
    let tmp_binary = tmp_dir.join("nexus_run_tmp");
    let tmp_path = tmp_binary.to_str().unwrap();

    // Build
    build(input, tmp_path, &BuildOptions::default())?;

    // Execute
    let status = std::process::Command::new(tmp_path)
        .args(args)
        .status()
        .map_err(|e| vec![CompileError::io(tmp_path, &e.to_string())])?;

    // Cleanup
    let _ = std::fs::remove_file(tmp_path);

    Ok(status.code().unwrap_or(1))
}
```

---

## 3. Messages d'Erreur

### Format des erreurs

Utiliser `ariadne` pour des messages d'erreur élégants avec source context :

```rust
use ariadne::{Report, ReportKind, Label, Source, Color};

pub fn print_error(error: &CompileError, sources: &HashMap<String, String>) {
    let source = &sources[&error.file];
    
    Report::build(ReportKind::Error, &error.file, error.span.start as usize)
        .with_message(&error.message)
        .with_label(
            Label::new((&error.file, error.span.start as usize..error.span.end as usize))
                .with_message(&error.detail)
                .with_color(Color::Red),
        )
        .with_help(error.hint.as_deref().unwrap_or(""))
        .finish()
        .print((&error.file, Source::from(source)))
        .unwrap();
}
```

### Exemple de sortie

```
Error: Type mismatch
  ┌─ src/main.nx:12:5
  │
12│     var x: i32 = "hello";
  │                  ^^^^^^^ Expected i32, found string
  │
  = help: Use `as` to cast between compatible types
```

```
Error: Unhandled exception
  ┌─ src/main.nx:25:5
  │
25│     var content = readFile("data.txt");
  │                   ^^^^^^^^^^^^^^^^^^^^ Function throws IOException
  │
  = help: Either wrap in try/catch or add `throws IOException` to this function
```

```
Warning [W001]: Unused variable
  ┌─ src/main.nx:8:9
  │
 8│     var unused = 42;
  │         ^^^^^^ Variable 'unused' is never used
  │
  = help: Prefix with _ to suppress: var _unused = 42;
```

### Catalogue d'erreurs

```rust
pub enum ErrorKind {
    // Lex errors
    E0001, // Unexpected character
    E0002, // Unterminated string
    E0003, // Invalid number literal

    // Parse errors
    E0100, // Unexpected token
    E0101, // Expected semicolon
    E0102, // Expected closing bracket
    E0103, // Expected type annotation

    // Sema errors
    E0200, // Undefined variable
    E0201, // Undefined function
    E0202, // Undefined type
    E0203, // Type mismatch
    E0204, // Wrong number of arguments
    E0205, // Duplicate definition
    E0206, // Unhandled exception (must catch or declare throws)
    E0207, // Cannot assign to immutable variable
    E0208, // Return type mismatch
    E0209, // Missing return statement
    E0210, // Cannot use 'this' outside of class
    E0211, // No such field on type
    E0212, // No such method on type
    E0213, // Generic type argument mismatch

    // Safety errors
    E0300, // Use after free
    E0301, // Double free
    E0302, // Null pointer dereference (possible null without check)
    E0303, // Data race (shared variable without lock)
    E0304, // Index out of bounds (compile-time detectable)
    E0305, // Dangling pointer (returned local pointer)

    // Safety warnings
    W0001, // Unused variable
    W0002, // Unused import
    W0003, // Shadowed variable
    W0004, // Empty catch block
    W0005, // Dead code after return/throw
    W0006, // Missing defer for malloc (not auto-defer eligible)
    W0007, // Variable could be immut
}
```

---

## 4. Configuration

### nexus.config.json

```json
{
    "name": "my-project",
    "version": "1.0.0",
    "entry": "src/main.nx",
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
            "W001": "warn",
            "W003": "off",
            "W007": "error"
        }
    }
}
```

### Chargement

```rust
pub fn load_config() -> Option<NexusConfig> {
    let path = std::path::Path::new("nexus.config.json");
    if !path.exists() { return None; }
    let content = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&content).ok()
}
```

---

## 5. Gestion des Modules et Imports

### Résolution des chemins d'import

```rust
pub fn resolve_import_path(current_file: &str, import_source: &str) -> String {
    match import_source {
        // Stdlib : "std/collections" → <nexus_install>/stdlib/std/collections.nx
        s if s.starts_with("std/") => {
            let stdlib_dir = get_stdlib_dir();
            format!("{}/{}.nx", stdlib_dir, s)
        }
        // Relatif : "./module" → relatif au fichier courant
        s if s.starts_with("./") || s.starts_with("../") => {
            let dir = std::path::Path::new(current_file).parent().unwrap();
            let resolved = dir.join(s);
            format!("{}.nx", resolved.display())
        }
        // Shared library : "./lib.so" → pas de résolution de source
        s if s.ends_with(".so") || s.ends_with(".dll") => {
            s.to_string()
        }
        // Module : "my-lib" → chercher dans node_modules style ou config
        _ => {
            format!("modules/{}.nx", import_source)
        }
    }
}
```

### Graphe de dépendances

```rust
pub fn resolve_imports(entry: &str, source: &str) -> Result<HashMap<String, String>, Vec<CompileError>> {
    let mut resolved = HashMap::new();
    let mut queue = vec![(entry.to_string(), source.to_string())];
    let mut visited = HashSet::new();

    while let Some((path, src)) = queue.pop() {
        if visited.contains(&path) { continue; }
        visited.insert(path.clone());

        // Quick parse pour extraire les imports
        let imports = extract_imports(&src);
        for import in imports {
            let resolved_path = resolve_import_path(&path, &import.source);
            if !visited.contains(&resolved_path) && !resolved_path.ends_with(".so") {
                let import_source = std::fs::read_to_string(&resolved_path)
                    .map_err(|_| vec![CompileError::import_not_found(&path, &import.source, &resolved_path)])?;
                queue.push((resolved_path.clone(), import_source.clone()));
            }
        }

        resolved.insert(path, src);
    }

    Ok(resolved)
}

/// Extraction rapide des imports sans parser l'AST complet.
/// Juste lex + cherche les patterns import { } from "...";
fn extract_imports(source: &str) -> Vec<RawImport> {
    let tokens = nexus_lexer::tokenize(source).unwrap_or_default();
    let mut imports = vec![];
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].token == Token::Import {
            // Chercher le "from" et le string literal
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
```

---

## 6. Compilation Multi-Fichiers

### Merge des ASTs

```rust
pub fn merge_programs(asts: Vec<(String, Program)>) -> Result<Program, Vec<CompileError>> {
    let mut all_declarations = vec![];
    let mut exported = HashMap::new(); // name → file

    for (file, program) in asts {
        for decl in program.declarations {
            if decl.is_export {
                if let Some(name) = decl.exported_name() {
                    if let Some(existing_file) = exported.get(&name) {
                        return Err(vec![CompileError::duplicate_export(&name, existing_file, &file)]);
                    }
                    exported.insert(name, file.clone());
                }
            }
            all_declarations.push(decl);
        }
    }

    Ok(Program {
        declarations: all_declarations,
        span: Span::dummy(),
    })
}
```

### Linking du runtime

```rust
pub fn link_binary(output: &str, options: &BuildOptions) -> Result<(), CompileError> {
    let runtime_lib = get_runtime_lib_path(); // libneuxs_runtime.a

    let mut cmd = std::process::Command::new("cc");
    cmd.arg(format!("{}.o", output))  // Object file from LLVM
       .arg("-o").arg(output)
       .arg(&runtime_lib)             // Nexus runtime (thread pool, allocator, etc.)
       .arg("-lpthread")              // Threads
       .arg("-lm")                    // Math
       .arg("-ldl");                  // Dynamic loading

    if options.static_link {
        cmd.arg("-static");
    }

    let status = cmd.status()
        .map_err(|e| CompileError::linker(&e.to_string()))?;

    if !status.success() {
        return Err(CompileError::linker("Linker failed"));
    }

    // Cleanup .o file
    let _ = std::fs::remove_file(format!("{}.o", output));

    Ok(())
}
```

---

## 7. Critères de Validation

- [ ] `nexus build hello.nx -o hello` produit un binaire exécutable
- [ ] `nexus run hello.nx` compile et exécute immédiatement
- [ ] `nexus check main.nx` vérifie sans produire de binaire
- [ ] `nexus fmt main.nx` formate le fichier en place
- [ ] `nexus lint main.nx` détecte les variables non utilisées
- [ ] `nexus init my-project` crée un dossier avec main.nx + nexus.config.json
- [ ] Les messages d'erreur affichent le contexte source avec des flèches colorées
- [ ] Les imports relatifs (`./module`) sont résolus correctement
- [ ] Les imports stdlib (`"std/collections"`) sont résolus correctement
- [ ] La compilation multi-fichiers fonctionne (imports croisés)
- [ ] Le binaire produit est standalone (pas de dépendance Nexus à l'exécution)
- [ ] `nexus build --optimize` produit un binaire plus rapide
- [ ] Temps de compilation : hello world < 500ms, programme 1000 lignes < 2s
