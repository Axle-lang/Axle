# 07 — CLI & build system (`axle_cli`)

> **Destinataire** : Agent Claude Code
> **Objectif** : Binaire principal `axle` avec toutes les sous-commandes, pipeline de build end-to-end.
> **Prérequis** : Tous les modules compilateur (01-06).
> **Crates** : `crates/axle_cli/` (L4). L'émission binaire (IR → .o → exécutable
> via lld) est dans `axle_codegen::binary` — plus de crate `axle_emit` séparée.

---

## SOMMAIRE

1. [Commandes CLI](#1-commandes-cli)
2. [Pipeline de build end-to-end](#2-pipeline-de-build)
3. [Émission binaire (`axle_codegen::binary`)](#3-axle_codegenbinary)
4. [Messages d'erreur (ariadne)](#4-messages-derreur)
5. [Configuration](#5-configuration)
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
axle version                        # Version du compilateur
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

    #[arg(short, long, global = true)]
    pub verbose: bool,

    #[arg(long, global = true)]
    pub no_color: bool,
}

#[derive(Subcommand)]
pub enum Commands {
    Build {
        input:  String,
        #[arg(short, long, default_value = "a.out")] output:   String,
        #[arg(long)] optimize: bool,                    // legacy shortcut for -O 2
        #[arg(short = 'O', default_value_t = 0)] opt_level: u8,
        #[arg(long, value_enum, default_value_t = EmitKind::Binary)] emit: EmitKind,
        #[arg(long)] debug:    bool,
        #[arg(long)] target:   Option<String>,
        #[arg(long)] check_flow_ownership: bool,
    },
    Run {
        input: String,
        #[arg(trailing_var_arg = true)] args: Vec<String>,
    },
    Check { input: String },
    Fmt   { path: String, #[arg(long)] check: bool },
    Lint  { path: String, #[arg(long)] fix: bool },
    Init  { name: String },
}
```

### Flags d'émission et d'optimisation

`axle build` produit un binaire natif par défaut. Les valeurs alternatives
de `--emit` court-circuitent la phase de link et écrivent l'artefact
intermédiaire :

| Flag | Sortie | Méthode `Compiler` |
|---|---|---|
| `--emit=binary` *(défaut)* | `.exe` / ELF | `compile_hir_to_binary` |
| `--emit=llvm`              | LLVM IR textuel `.ll` | `compile_hir_to_ir_str` |
| `--emit=bitcode`           | LLVM bitcode `.bc`    | `compile_hir_to_bitcode` |
| `--emit=asm`               | Native assembly `.s`  | `TargetMachine::write_to_file(FileType::Asm)` |
| `--emit=object`            | Native object `.o` / `.obj` (pre-link) | `TargetMachine::write_to_file(FileType::Object)` |
| `--emit=hir`               | `axle_sema::pretty` dump du `HirProgram` | pretty-printer dédié |
| `--emit=ast`               | Dump `{:#?}` du `axle_ast::Program` | provisoire (debug) |

`-O <0..3>` choisit le niveau d'optimisation IR. `-O 0` saute toute
passe (la sortie est bit-équivalente au pipeline pré-passes). `-O 1..3`
exécutent le New Pass Manager LLVM via `Module::run_passes("default<O…>")`
— mêmes phases que `clang -Ox`. `--optimize` reste accepté comme
raccourci pour `-O 2` (compatibilité).

Le CPU cible bascule automatiquement de `generic` à `host` quand
`-O >= 1` (cf. `binary::TargetCpu`). `-O 0` conserve `generic` pour
préserver la reproductibilité des builds (CI, stdlib bitcode).

---

## 2. Pipeline de Build End-to-End

> **Note** : the listing below is a *pedagogical* sketch of the
> pipeline shape. The real entry points live in
> `crates/axle_cli/src/pipeline.rs` (`PipelineOptions`,
> `run_pipeline_with_opts`, `compile_to_binary_with_opts`,
> `compile_emit_with_opts`, `analyze_capturing_with_opts`).
> Function signatures shown here are illustrative.

```rust
//! Layer: L4 — Interface
//! Orchestration du pipeline complet. Ne contient PAS de logique de compilation.

pub struct PipelineOptions {
    pub optimize: bool,
    pub opt_level: u8,
    pub debug:    bool,
    pub target:   Option<String>,
    pub verbose:  bool,
    pub check_flow_ownership: bool,
    // … see crates/axle_cli/src/pipeline.rs for the full list
}

pub fn build(input: &str, output: &str, options: &PipelineOptions)
    -> Result<(), Vec<CompileError>>
{
    let timer = std::time::Instant::now();

    // 1. Vérifier l'extension
    if !input.ends_with(".axle") {
        return Err(vec![CompileError::invalid_extension(input)]);
    }

    // 2. Lire le fichier source
    let source = std::fs::read_to_string(input)
        .map_err(|e| vec![CompileError::io(input, &e.to_string())])?;

    // 3. Résoudre les imports récursivement (avec détection de cycles)
    let sources = resolve_imports(input, &source)?;
    if options.verbose { eprintln!("[import] {} files", sources.len()); }

    // 4. Lexer chaque fichier
    let mut all_tokens = Vec::new();
    for (path, src) in &sources {
        let t0 = std::time::Instant::now();
        let tokens = axle_lexer::tokenize(src)
            .map_err(|errs| errs.into_iter().map(|e| CompileError::lex(e.with_file(path))).collect::<Vec<_>>())?;
        if options.verbose { eprintln!("[lex] {} {} tokens {:?}", path, tokens.len(), t0.elapsed()); }
        all_tokens.push((path.clone(), tokens));
    }

    // 5. Parser chaque fichier
    let mut all_asts = Vec::new();
    for (path, tokens) in &all_tokens {
        let t0 = std::time::Instant::now();
        let ast = axle_parser::parse(tokens.clone(), sources[path].clone())
            .map_err(|errs| errs.into_iter().map(|e| CompileError::parse(e.with_file(path))).collect::<Vec<_>>())?;
        if options.verbose { eprintln!("[parse] {} decls {:?}", ast.declarations.len(), t0.elapsed()); }
        all_asts.push((path.clone(), ast));
    }

    // 6. Charger et pré-parser la stdlib (axle_cli, jamais axle_sema)
    let stdlib_decls = load_stdlib_declarations()?;

    // 7. Merge tous les ASTs
    let program = merge_programs(all_asts)?;

    // 8. Analyse sémantique — AST → HIR avec toutes les passes
    //    de vérification (ownership, exception, type, escape) intégrées.
    //    Retourne `HirProgram` direct — pas de wrapper TypedProgram,
    //    pas de phase `axle_safety` séparée (voir 04-SEMA et 05-SAFETY).
    let t0 = std::time::Instant::now();
    let hir = axle_sema::analyze_with_opts(&program,
        AnalyzeOptions::with_stdlib(stdlib_metadata()))
        .map_err(|errs| errs.into_iter().map(CompileError::sema).collect::<Vec<_>>())?;
    if options.verbose { eprintln!("[sema] {:?}", t0.elapsed()); }

    // 9. Codegen + émission binaire
    //    HIR → LLVM IR → .o → binaire (lld) en un seul appel.
    //    `axle_codegen::Compiler::compile_hir_to_binary` orchestre
    //    tout ; pas de crate `axle_emit` séparée.
    let t0 = std::time::Instant::now();
    axle_codegen::Compiler::new(input)
        .with_target(target_spec_from(options))
        .compile_hir_to_binary(&hir, std::path::Path::new(output))
        .map_err(|errs| errs.into_iter().map(CompileError::codegen).collect::<Vec<_>>())?;
    if options.verbose { eprintln!("[codegen] {:?}", t0.elapsed()); }

    let elapsed = timer.elapsed();
    println!("{}  Compiled {} → {} in {:.1}ms", "✓".green().bold(), input, output, elapsed.as_secs_f64() * 1000.0);
    Ok(())
}

pub fn run(input: &str, args: &[String]) -> Result<i32, Vec<CompileError>> {
    let tmp   = std::env::temp_dir().join("axle_run_tmp");
    let tmp_s = tmp.to_str().unwrap();
    build(input, tmp_s, &PipelineOptions::default())?;
    let status = std::process::Command::new(tmp_s).args(args).status()
        .map_err(|e| vec![CompileError::io(tmp_s, &e.to_string())])?;
    std::fs::remove_file(&tmp).ok();
    Ok(status.code().unwrap_or(1))
}
```

### Chargement de la stdlib

**Règle R-03** : la stdlib est chargée par `axle_cli`, injectée dans `axle_sema`. Jamais d'I/O dans `axle_sema`.

```rust
fn load_stdlib_declarations() -> Result<Vec<Declaration>, Vec<CompileError>> {
    let stdlib_dir = get_stdlib_dir();
    let mut decls  = Vec::new();

    for entry in std::fs::read_dir(&stdlib_dir)
        .map_err(|e| vec![CompileError::io(&stdlib_dir, &e.to_string())])?
    {
        let path = entry.map_err(|e| vec![CompileError::io(&stdlib_dir, &e.to_string())])?.path();
        if path.extension().and_then(|e| e.to_str()) != Some("axle") { continue; }

        let source = std::fs::read_to_string(&path)
            .map_err(|e| vec![CompileError::io(path.to_str().unwrap(), &e.to_string())])?;
        let tokens  = axle_lexer::tokenize(&source)
            .map_err(|errs| errs.into_iter().map(CompileError::lex).collect::<Vec<_>>())?;
        let program = axle_parser::parse(tokens, source)
            .map_err(|errs| errs.into_iter().map(CompileError::parse).collect::<Vec<_>>())?;
        decls.extend(program.declarations);
    }
    Ok(decls)
}

fn get_stdlib_dir() -> String {
    std::env::var("AXLE_STDLIB_DIR")
        .unwrap_or_else(|_| {
            let exe = std::env::current_exe().unwrap();
            exe.parent().unwrap().join("../stdlib/std").to_string_lossy().into_owned()
        })
}
```

---

## 3. `axle_codegen::binary`

**Règle R-05 stricte** : toute la logique IR → binaire vit dans
`axle_codegen::binary` (module interne à `axle_codegen`). Aucun
`Command::new("llc")` dans `axle_cli`. La crate `axle_emit` qui
portait ça initialement a été fusionnée — la séparation n'avait
pas de raison d'être, les deux crates ont exactement les mêmes
dépendances (inkwell + subprocess lld).

Le link réel utilise **lld** :
- Windows MSVC : `lld-link.exe` directement (`binary/linker.rs`).
- ELF / Mach-O : `cc -fuse-ld=lld` (`clang` ou `gcc` driver), avec
  fallback sur `ld.lld-NN` si nécessaire.
- Pas de `cc … -lpthread -lm -ldl` brut — toutes les libs runtime
  sont collectées par `binary/lib_lookup.rs` puis passées au
  driver.

L'entrée publique côté CLI est
`axle_codegen::Compiler::compile_hir_to_binary(&hir, output)`.
Exemple simplifié :

```rust
// crates/axle_codegen/src/binary/mod.rs (interne)

pub fn module_to_binary<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    output: &Path,
) -> Result<(), CodegenError> {
    // 1. Vérifier le module LLVM
    module.verify().map_err(|e| CodegenError::LlvmError { message: e.to_string() })?;

    // 2. Optimisations (LLVM PassManager)
    if /* opt enabled */ {
        let pm = PassManager::create(());
        pm.add_instruction_combining_pass();
        pm.add_reassociate_pass();
        pm.add_gvn_pass();
        pm.add_cfg_simplification_pass();
        pm.add_basic_alias_analysis_pass();
        pm.add_promote_memory_to_register_pass();
        pm.run_on(module);
    }

    // 3. Fichier objet (.o)
    let triple = options.target.as_deref()
        .map(TargetTriple::create)
        .unwrap_or_else(TargetMachine::get_default_triple);

    Target::initialize_all(&InitializationConfig::default());
    let target  = Target::from_triple(&triple)
        .map_err(|e| CodegenError::LlvmError { message: e.to_string() })?;
    let machine = target.create_target_machine(
        &triple, "generic", "",
        if options.optimize { OptimizationLevel::Default } else { OptimizationLevel::None },
        RelocMode::Default, CodeModel::Default,
    ).ok_or(CodegenError::Internal("target machine create failed".into()))?;

    let obj_path = output.with_extension("o");
    machine.write_to_file(module, FileType::Object, &obj_path)
        .map_err(|e| CodegenError::LlvmError { message: e.to_string() })?;

    // 4. Linking via lld — lld-link.exe (Windows MSVC), or
    //    `cc -fuse-ld=lld` driver (ELF / Mach-O). Library list
    //    is built by binary/lib_lookup.rs (runtime + stdlib +
    //    platform-specific deps).
    binary::linker::link(&obj_path, output, &lib_list, &triple)?;

    // 5. Nettoyage
    std::fs::remove_file(&obj_path).ok();
    Ok(())
}

fn get_runtime_lib_path() -> String {
    std::env::var("AXLE_RUNTIME_LIB").unwrap_or_else(|_| {
        let exe = std::env::current_exe().unwrap();
        exe.parent().unwrap().join("../lib/libaxle_runtime.a").to_string_lossy().into_owned()
    })
}
```

---

## 4. Messages d'Erreur

### Format visuel

```
error[E0001]: Type mismatch
  --> src/main.axle:15:12
   |
15 |     const x: i32 = "hello"
   |                    ^^^^^^^ Expected i32, found string
   |
   = help: Use an integer literal: const x: i32 = 42
```

> **Note** : le rendu utilise `axle_diagnostics` + `colored` —
> **pas** `ariadne` (qui n'est pas une dépendance du workspace).
> Le format ci-dessus est représentatif ; le `ariadne` plus
> élaboré peut être réintroduit plus tard, mais aujourd'hui le
> compilateur livre un format `cargo`-style minimal.

### Catalogue des codes d'erreur

Le catalogue canonique vit dans le code, pas dans ce document. Les
trois enums sources sont :

- **Sema** : `crates/axle_sema/src/error/code.rs` (`ErrorCode`) —
  voir `04-SEMA.md` §6.
- **Codegen** : `crates/axle_codegen/src/error/code.rs`.
- **Parser / Lexer** : leurs propres `ErrorCode` enums.

Sema émet les codes documentés en `04-SEMA.md` §6 (`E0001` Type
mismatch, `E0005` Unhandled exception, `E0008` / `E0013` break /
continue outside loop, `E0009` return type mismatch, `E0014`
Undefined type, `E0280` / `E0281` ownership rules, `E0501`-`E0508`
ownership flow, `E0517` non-Range iterable). Les ranges `E0200+` /
`E0300+` historiques de cette table ont été abandonnés au profit
des familles `E000x` / `E028x` / `E050x`.

### Implémentation

`axle_diagnostics::Diagnostic` regroupe `(code, severity, span,
message, hint)`. Le rendu se fait via les helpers de la même
crate. Les colorisations en TTY passent par la crate `colored`
(le mode no-color est sélectionné automatiquement quand stderr
n'est pas une TTY).

---

## 5. Configuration

```json
{
    "name":       "my-project",
    "version":    "1.0.0",
    "entry":      "src/main.axle",
    "output":     "build/app",
    "optimize":   false,
    "debug":      true,
    "target":     "native",
    "dependencies": {},
    "format": {
        "indent_size":     4,
        "max_line_width":  100,
        "trailing_comma":  true
    },
    "lint": {
        "rules": {
            "W0001": "warn",
            "W0006": "error"
        }
    }
}
```

---

## 6. Gestion des Imports

### Syntaxe

```axle
import { ArrayList, HashMap }   from "std/collections";
import { Thread, Mutex }        from "std/thread";
import { Thread as T }          from "std/thread";
import { processData }          from "./utils";
import { nativeFunc }           from "./libcustom.so";
```

### Résolution des chemins

```rust
pub fn resolve_import_path(current_file: &str, source: &str) -> String {
    match source {
        s if s.starts_with("std/")                                      => format!("{}/{}.axle", get_stdlib_dir(), s),
        s if s.starts_with("./") || s.starts_with("../")               => {
            let dir = std::path::Path::new(current_file).parent().unwrap();
            format!("{}.axle", dir.join(s).display())
        }
        s if s.ends_with(".so") || s.ends_with(".dll") || s.ends_with(".dylib") => s.to_string(),
        _ => format!("modules/{}.axle", source),
    }
}
```

### Résolution récursive avec détection de cycles

```rust
pub fn resolve_imports(entry: &str, source: &str) -> Result<IndexMap<String, String>, Vec<CompileError>> {
    let mut resolved:    IndexMap<String, String> = IndexMap::new();
    let mut stack:       Vec<(String, String)>    = vec![(entry.to_string(), source.to_string())];
    let mut visited:     HashSet<String>          = HashSet::new();
    let mut in_progress: HashSet<String>          = HashSet::new();

    while let Some((path, src)) = stack.pop() {
        if visited.contains(&path) { continue; }
        if in_progress.contains(&path) {
            return Err(vec![CompileError::circular_import(&path)]);
        }
        in_progress.insert(path.clone());

        for import in extract_imports_fast(&src) {
            let resolved_path = resolve_import_path(&path, &import.source);
            if resolved_path.ends_with(".so") || resolved_path.ends_with(".dll") { continue; }
            if !visited.contains(&resolved_path) {
                let import_src = std::fs::read_to_string(&resolved_path)
                    .map_err(|_| vec![CompileError::import_not_found(&path, &import.source, &resolved_path)])?;
                stack.push((resolved_path, import_src));
            }
        }

        in_progress.remove(&path);
        visited.insert(path.clone());
        resolved.insert(path, src);
    }
    Ok(resolved)
}
```

### Merge des ASTs

> **Note**: cross-file visibility is currently file-private — every
> declaration is reachable within its own file only. A future
> `pub` / module-visibility design will reintroduce export
> tracking; the legacy `is_export` flag was removed alongside the
> `import { X } from "…"` syntax.

```rust
pub fn merge_programs(asts: Vec<(String, Program)>) -> Result<Program, Vec<CompileError>> {
    let mut all_decls = Vec::new();
    for (_file, program) in asts {
        all_decls.extend(program.declarations);
    }
    Ok(Program { declarations: all_decls, span: Span::dummy() })
}
```

---

## 7. Critères de Validation

- [ ] `axle build hello.axle -o hello && ./hello` affiche "Hello, Axle!"
- [ ] `axle run hello.axle` compile et exécute
- [ ] `axle check main.axle` vérifie sans produire de binaire
- [ ] `axle init my-project` crée `main.axle` + `axle.config.json`
- [ ] Fichiers sans `.axle` → erreur claire
- [ ] Messages d'erreur avec contexte source + couleurs (axle_diagnostics + colored)
- [ ] La stdlib est chargée par `axle_cli` (pas `axle_sema`)
- [ ] Imports `"std/..."` → résolus vers `stdlib/std/*.axle`
- [ ] Imports relatifs `"./module"` → résolus correctement
- [ ] Détection de cycles dans les imports → erreur claire
- [ ] L'émission binaire vit dans `axle_codegen::binary` — aucun `Command::new("llc")` dans `axle_cli`
- [ ] `axle build --optimize` produit un binaire avec LLVM O2
- [ ] Temps de compilation : hello world < 500ms, 1000 lignes < 2s

**Prochaine étape** → [08-STDLIB.md](08-STDLIB.md)
