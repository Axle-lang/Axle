# 14 — GPU SUPPORT (@gpu)

> **Destinataire** : Agent Claude Code
> **Objectif** : Support natif GPU via l'annotation `@gpu` — compilation vers PTX (NVIDIA), GCN (AMD), SPIR-V (OpenCL), exécution synchrone et asynchrone.
> **Prérequis** : Compilateur fonctionnel (01-07), Runtime thread pool (09)
> **Estimation** : 2-3 mois (Phase 1-3 en priorité)

---

## SOMMAIRE

1. [Philosophie](#1-philosophie)
2. [Syntaxe](#2-syntaxe)
3. [Modèle d'exécution](#3-modèle-dexécution)
4. [Cibles GPU supportées](#4-cibles-gpu)
5. [Architecture Fat Binary](#5-fat-binary)
6. [Changements lexer/parser/AST](#6-changements-compilateur)
7. [Changements sémantique](#7-sémantique)
8. [Codegen LLVM](#8-codegen-llvm)
9. [Runtime GPU](#9-runtime-gpu)
10. [Restrictions des fonctions @gpu](#10-restrictions)
11. [Exemples complets](#11-exemples)
12. [Checklist d'implémentation](#12-checklist)
13. [Critères de validation](#13-validation)

---

## 1. Philosophie

### Deux modes, zéro complexité

```
Appel direct          → synchrone  : CPU bloque jusqu'à la fin du kernel
gpu_enqueue(fn, args) → asynchrone : retourne Future<T> immédiatement
```

**Règle clé** : GPU utilise les primitives Axle existantes. Pas de nouveau mot-clé, pas de nouveau type. Juste l'annotation `@gpu` sur une fonction et `gpu_enqueue` dans la stdlib.

### Compatibilité avec le modèle de concurrence existant

```
spawn fn()           → Thread pool (CPU-bound)    → Future<T>
gpu_enqueue(fn, ...) → GPU worker thread           → Future<T>
async fn + await     → State machine (I/O-bound)  → AsyncFuture<T>
```

`gpu_enqueue` retourne un `Future<T>` — le même type que `spawn`. L'attente se fait avec `.get()`.

---

## 2. Syntaxe

### Déclaration d'une fonction GPU

```axle
// Annotation @gpu avant la déclaration de fonction
@gpu
void matrixMultiply(ptr<float> A, ptr<float> B, ptr<float> C, int N) {
    // Code kernel — computation pure, pas d'I/O
    // Exécuté sur chaque thread GPU
}

@gpu
void processImage(ptr<byte> pixels, int width, int height, float blurStrength) {
    // Traitement d'image pixel par pixel
}

@gpu
int calculateNorm(ptr<float> vector, int len) {
    // Calcul sur GPU, retour d'une valeur
    return 0;  // placeholder
}
```

### Appel synchrone (bloquant)

```axle
void main() {
    ptr<float>? A = malloc<float>(1024 * 1024);
    ptr<float>? B = malloc<float>(1024 * 1024);
    ptr<float>? C = malloc<float>(1024 * 1024);
    defer free(A);
    defer free(B);
    defer free(C);

    // Appel direct — CPU BLOQUE jusqu'à la fin du kernel GPU
    matrixMultiply(A, B, C, 1024);

    print("GPU computation complete");
}
```

### Appel asynchrone (non-bloquant) via gpu_enqueue

```axle
import { gpu_enqueue } from "std/gpu";

void main() {
    ptr<float>? A = malloc<float>(1024 * 1024);
    ptr<float>? B = malloc<float>(1024 * 1024);
    ptr<float>? C = malloc<float>(1024 * 1024);
    defer free(A);
    defer free(B);
    defer free(C);

    // Enqueue dans la GPU queue — retourne immédiatement
    Future<void> task = gpu_enqueue(matrixMultiply, A, B, C, 1024);

    // CPU continue en parallèle
    print("GPU task queued");
    doOtherWork();

    // Attendre si besoin
    task.get();
    print("GPU computation complete");
}
```

### Multiples tâches GPU en parallèle

```axle
import { gpu_enqueue } from "std/gpu";

void processBatch() {
    ptr<byte>? img1 = loadImage("photo1.png");
    ptr<byte>? img2 = loadImage("photo2.png");
    ptr<byte>? img3 = loadImage("photo3.png");
    defer free(img1);
    defer free(img2);
    defer free(img3);

    // Enqueue 3 tasks GPU
    Future<void> t1 = gpu_enqueue(blur, img1, W, H, 5.0);
    Future<void> t2 = gpu_enqueue(blur, img2, W, H, 5.0);
    Future<void> t3 = gpu_enqueue(blur, img3, W, H, 5.0);

    // Attendre tous les 3
    t1.get();
    t2.get();
    t3.get();

    print("All images processed");
}
```

### GPU + CPU en parallèle

```axle
import { gpu_enqueue } from "std/gpu";

@gpu
void heavyGpuCompute(ptr<float> data, int N) { /* ... */ }

void cpuWork() {
    int sum = 0;
    for (int i in 0..1000000) { sum += i; }
    print("CPU work done: ${sum}");
}

void main() {
    ptr<float>? data = malloc<float>(1000000);
    defer free(data);

    // Lancer GPU en arrière-plan
    Future<void> gpuTask = gpu_enqueue(heavyGpuCompute, data, 1000000);

    // CPU travaille en parallèle
    cpuWork();

    // Synchroniser
    gpuTask.get();
    print("Both done");
}
```

---

## 3. Modèle d'Exécution

### Synchrone

```
CPU : matrixMultiply(A, B, C, 1024)
      │
      ▼  __axle_gpu_launch(kernel, args)
GPU : Démarre le kernel
      │
CPU : BLOQUE (attend GPU via __axle_gpu_wait)
      │
GPU : Calcule...
      │
GPU : Terminé
      │
CPU : Reprend et continue
```

### Asynchrone

```
CPU : gpu_enqueue(matrixMultiply, A, B, C, 1024)
      │
      ▼  Ajoute à la GPU queue
      │  Retourne Future<void> immédiatement
      │
CPU : continue (print, doOtherWork, etc.)
      │
                    GPU Worker Thread :
                    Pop task from queue
                    Launch kernel
                    Wait for GPU
                    Complete Future<void>
      │
CPU : task.get()
      │  Si GPU pas fini : attend
      │  Si GPU fini     : retour immédiat
      │
CPU : Continue
```

### Performance comparative

```
10 matrixMultiply séquentiels (sync) :
  Task 1 : 1s GPU
  Task 2 : 1s GPU
  ...
  Total  : ~10s

10 gpu_enqueue (async) :
  Enqueue 10 tasks en ~10ms
  GPU Worker exécute séquentiellement
  Mais CPU ne bloque pas pendant ce temps
  Total wall clock: ~10s GPU + 0ms CPU overhead
  Avantage : CPU + GPU peuvent travailler simultanément
```

---

## 4. Cibles GPU Supportées

### NVIDIA — PTX

```bash
# Le compilateur génère du LLVM IR avec target nvptx64
llc -march=nvptx64 -mcpu=sm_80 program.ll -o program.ptx
```

**Architectures** : Kepler, Maxwell, Pascal, Volta, Ampere, Ada Lovelace
**Runtime** : CUDA SDK / NVIDIA CUDA Toolkit

### AMD — GCN

```bash
llc -march=amdgcn -mcpu=gfx1030 program.ll -o program.asm
```

**Architectures** : Polaris, Vega, RDNA, RDNA 2, RDNA 3
**Runtime** : ROCm, HIP runtime

### OpenCL — SPIR-V (cross-vendor)

```bash
llc -march=spirv program.ll -o program.spv
```

**Devices** : NVIDIA, AMD, Intel, Apple, tout device OpenCL
**Fallback** : CPU via OpenCL software implementation

### Détection runtime

```rust
// crates/axle_runtime/src/gpu/detect.rs

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GpuBackend {
    Nvidia,   // CUDA
    Amd,      // HIP/ROCm
    OpenCL,   // SPIR-V
    None,     // Fallback CPU (pas de GPU ou pas de driver)
}

pub fn detect_gpu() -> GpuBackend {
    // Tester dans l'ordre : NVIDIA, AMD, OpenCL
    if nvidia_available() { return GpuBackend::Nvidia; }
    if amd_available()    { return GpuBackend::Amd; }
    if opencl_available() { return GpuBackend::OpenCL; }
    GpuBackend::None
}
```

---

## 5. Architecture Fat Binary

### Structure du binaire final

```
program (binaire natif)
├── CPU code (x86-64 ou ARM, depuis axle_codegen)
├── GPU NVIDIA kernel (PTX bytecode, embedded)
├── GPU AMD kernel (GCN bytecode, embedded)
├── GPU OpenCL kernel (SPIR-V bytecode, embedded)
└── axle_runtime
    ├── GPU queue (FIFO, thread-safe)
    ├── GPU worker thread (unique, dédié)
    ├── Kernel loader (détecte et charge la bonne version)
    └── Future<T> infrastructure
```

### Génération lors de la compilation

```bash
axle build main.axle --gpu nvidia    # Seulement NVIDIA
axle build main.axle --gpu all       # Fat binary (défaut si GPU detectable)
axle build main.axle --no-gpu        # Désactiver GPU
```

### Chargement au démarrage

```rust
// Dans axle_runtime_init() — appelé automatiquement au démarrage du programme
pub fn init_gpu_runtime() {
    let backend = detect_gpu();
    match backend {
        GpuBackend::Nvidia => load_nvidia_kernels(EMBEDDED_PTX_BYTECODE),
        GpuBackend::Amd    => load_amd_kernels(EMBEDDED_GCN_BYTECODE),
        GpuBackend::OpenCL => load_opencl_kernels(EMBEDDED_SPIRV_BYTECODE),
        GpuBackend::None   => {
            // Fallback : les fonctions @gpu seront exécutées sur CPU
            // (séquentiellement, sans parallélisme SIMD)
            log_warning("No GPU detected — @gpu functions will run on CPU");
        }
    }
}
```

---

## 6. Changements Compilateur

### 6.1 Lexer (01-LEXER)

Ajouter le token `@gpu` :

```rust
// Dans axle_lexer — logos
// Note : @ est déjà lexé pour les annotations en général
// @gpu est parsé comme Token::At + Token::Identifier("gpu")
// Aucun token dédié nécessaire — l'annotation est parsée dans le parser
```

### 6.2 AST (02-AST)

```rust
// Dans axle_ast — FunctionDecl
pub struct FunctionDecl {
    pub name:        String,
    pub params:      Vec<Parameter>,
    pub return_type: AxleType,
    pub body:        Block,
    pub is_async:    bool,
    pub is_gpu:      bool,   // ← NOUVEAU : true si @gpu
    pub annotations: Vec<Annotation>,
    pub span:        Span,
    // ...
}

// GpuCallKind pour distinguer sync vs async dans le codegen
#[derive(Debug, Clone)]
pub enum GpuCallKind {
    Synchronous,   // Appel direct  → __axle_gpu_launch + __axle_gpu_wait
    Async,         // gpu_enqueue() → __axle_gpu_enqueue → Future<T>
}
```

### 6.3 Parser (03-PARSER)

```rust
// Dans parse_declaration() — détecter @gpu avant la fonction
fn parse_annotations(&mut self) -> Vec<Annotation> {
    let mut annotations = vec![];
    while self.peek() == Token::At {
        self.advance(); // consommer @
        let name = self.expect_identifier().unwrap();
        annotations.push(Annotation { name, args: vec![] });
    }
    annotations
}

fn parse_function_decl(&mut self, annotations: Vec<Annotation>, ...) -> FunctionDecl {
    let is_gpu = annotations.iter().any(|a| a.name == "gpu");
    // ... parser le reste normalement
    FunctionDecl {
        is_gpu,
        annotations,
        // ...
    }
}
```

---

## 7. Sémantique

### Règles de validation pour @gpu

```rust
fn check_gpu_function(&mut self, func: &FunctionDecl) {
    if !func.is_gpu { return; }

    // Règle 1 : @gpu ne peut pas être async
    if func.is_async {
        self.error(SemanticError::GpuFunctionCannotBeAsync {
            name: func.name.clone(),
            span: func.span,
        });
    }

    // Règle 2 : Valider le body — pas d'I/O, pas de récursion
    self.validate_gpu_body(&func.body, &func.name);
}

fn validate_gpu_body(&mut self, block: &Block, func_name: &str) {
    visit_all_expressions(block, |expr| {
        match &expr.kind {
            // ❌ Appels I/O interdits
            ExpressionKind::FunctionCall { callee, .. } => {
                if let ExpressionKind::Identifier(name) = &callee.kind {
                    if is_io_function(name) {
                        self.error(SemanticError::GpuFunctionHasIO {
                            func_name: func_name.into(),
                            io_call: name.clone(),
                            span: expr.span,
                        });
                    }
                    // ❌ Récursion interdite
                    if name == func_name {
                        self.error(SemanticError::GpuFunctionRecursive {
                            func_name: func_name.into(),
                            span: expr.span,
                        });
                    }
                }
            }
            // ❌ new Object() interdit (allocation dynamique complexe)
            ExpressionKind::New { .. } => {
                self.warning(SemanticWarning::GpuFunctionDynamicAlloc {
                    func_name: func_name.into(),
                    span: expr.span,
                });
            }
            _ => {}
        }
    });
}

fn is_io_function(name: &str) -> bool {
    matches!(name, "print" | "openFile" | "readFile" | "writeFile" | "http_get" | "http_post" | ...)
}
```

### Nouvelles erreurs sémantiques pour GPU

```rust
// Dans axle_common::SemanticError
GpuFunctionCannotBeAsync { name: String, span: Span },       // E0280
GpuFunctionHasIO { func_name: String, io_call: String, span: Span },  // E0281
GpuFunctionRecursive { func_name: String, span: Span },      // E0282
GpuEnqueueOnNonGpuFunction { name: String, span: Span },     // E0283
```

---

## 8. Codegen LLVM

### Stratégie

Les fonctions `@gpu` sont compilées deux fois :
1. **Version GPU** : LLVM IR avec target `nvptx64`/`amdgcn`/`spirv`
2. **Version CPU (fallback)** : LLVM IR normal, pour les systèmes sans GPU

### Codegen version synchrone

```rust
fn codegen_gpu_function_sync(&mut self, func: &FunctionDecl) -> Result<(), CodegenError> {
    // Générer le wrapper synchrone appelé par l'utilisateur
    // Le vrai kernel est dans le bitcode GPU séparé

    let param_types: Vec<BasicMetadataTypeEnum> = func.params.iter()
        .map(|p| Ok(self.type_mapper.map_type(&p.param_type)?.into()))
        .collect::<Result<_, _>>()?;

    let fn_type = self.context.void_type().fn_type(&param_types, false);
    let wrapper = self.module.add_function(&func.name, fn_type, None);

    let entry = self.context.append_basic_block(wrapper, "entry");
    self.builder.position_at_end(entry);

    // Préparer les arguments
    let args_struct = self.pack_gpu_args(wrapper, &func.params)?;

    // Appeler __axle_gpu_launch(kernel_name_ptr, args_ptr)
    let kernel_name = self.create_string_constant(&func.name)?;
    let launch_fn = self.runtime_fns.get(axle_common::abi::ABI_GPU_LAUNCH)
        .ok_or(CodegenError::MissingRuntimeFn { name: axle_common::abi::ABI_GPU_LAUNCH })?;
    self.builder.build_call(*launch_fn, &[kernel_name.into(), args_struct.into()], "")
        .map_err(CodegenError::from)?;

    // Attendre la fin du kernel GPU (bloquant)
    let wait_fn = self.runtime_fns.get(axle_common::abi::ABI_GPU_WAIT)
        .ok_or(CodegenError::MissingRuntimeFn { name: axle_common::abi::ABI_GPU_WAIT })?;
    self.builder.build_call(*wait_fn, &[], "").map_err(CodegenError::from)?;

    self.builder.build_return(None).map_err(CodegenError::from)?;
    Ok(())
}
```

### ABI GPU dans axle_common

```rust
// axle_common/src/abi.rs
// GPU runtime ABI
pub const ABI_GPU_LAUNCH:   &str = "__axle_gpu_launch";
pub const ABI_GPU_WAIT:     &str = "__axle_gpu_wait";
pub const ABI_GPU_ENQUEUE:  &str = "__axle_gpu_enqueue";
pub const ABI_GPU_DETECT:   &str = "__axle_gpu_detect";
pub const ABI_GPU_INIT:     &str = "__axle_gpu_init";
```

---

## 9. Runtime GPU

### GPUQueue

```rust
// crates/axle_runtime/src/gpu/queue.rs

use std::sync::{Arc, Mutex};
use std::collections::VecDeque;

pub struct GpuTask {
    pub kernel_name: String,
    pub args_ptr:    *mut u8,
    pub future:      Arc<AxleFuture<()>>,
}

pub struct GpuQueue {
    queue:  Mutex<VecDeque<GpuTask>>,
    condvar: std::sync::Condvar,
}

impl GpuQueue {
    pub fn push(&self, task: GpuTask) {
        let mut q = self.queue.lock().unwrap();
        q.push_back(task);
        self.condvar.notify_one();
    }

    pub fn pop_blocking(&self) -> GpuTask {
        let mut q = self.queue.lock().unwrap();
        loop {
            if let Some(task) = q.pop_front() { return task; }
            q = self.condvar.wait(q).unwrap();
        }
    }
}
```

### GPU Worker Thread

```rust
// crates/axle_runtime/src/gpu/worker.rs

pub fn start_gpu_worker(queue: Arc<GpuQueue>, backend: GpuBackend) {
    std::thread::Builder::new()
        .name("axle-gpu-worker".into())
        .spawn(move || {
            loop {
                let task = queue.pop_blocking();
                execute_gpu_task(&task, backend);
                task.future.resolve(());
            }
        })
        .expect("Failed to start GPU worker thread");
}

fn execute_gpu_task(task: &GpuTask, backend: GpuBackend) {
    match backend {
        GpuBackend::Nvidia => execute_nvidia_kernel(&task.kernel_name, task.args_ptr),
        GpuBackend::Amd    => execute_amd_kernel(&task.kernel_name, task.args_ptr),
        GpuBackend::OpenCL => execute_opencl_kernel(&task.kernel_name, task.args_ptr),
        GpuBackend::None   => execute_cpu_fallback(&task.kernel_name, task.args_ptr),
    }
}
```

### FFI exports

```rust
// FFI — appelés depuis le LLVM IR généré

#[no_mangle]
pub extern "C" fn __axle_gpu_launch(kernel_name: *const u8, args: *mut u8) {
    // Lancer le kernel GPU de manière synchrone (bloquant)
    let name = unsafe { std::ffi::CStr::from_ptr(kernel_name as *const i8) }
        .to_str().unwrap();
    GLOBAL_GPU.launch_sync(name, args);
}

#[no_mangle]
pub extern "C" fn __axle_gpu_wait() {
    // Attendre que le kernel en cours soit terminé
    GLOBAL_GPU.wait();
}

#[no_mangle]
pub extern "C" fn __axle_gpu_enqueue(kernel_name: *const u8, args: *mut u8) -> *mut u8 {
    // Ajouter à la queue, retourner un Future<void>
    let name = unsafe { std::ffi::CStr::from_ptr(kernel_name as *const i8) }
        .to_str().unwrap().to_string();
    let (future, resolver) = AxleFuture::<()>::new();
    GLOBAL_GPU_QUEUE.push(GpuTask {
        kernel_name: name,
        args_ptr: args,
        future: Arc::new(future),
    });
    Box::into_raw(Box::new(resolver)) as *mut u8
}
```

---

## 10. Restrictions des Fonctions @gpu

### Ce qui est INTERDIT dans une @gpu function

```axle
// ❌ I/O (fichiers, réseau, console)
@gpu
void bad1() {
    print("Hello");          // E0281 : GPU function has I/O
    openFile("data.txt");    // E0281
}

// ❌ Récursion
@gpu
int bad2(int n) {
    if (n <= 0) return 1;
    return n * bad2(n - 1); // E0282 : GPU function is recursive
}

// ❌ async
@gpu
async void bad3() { }       // E0280 : GPU function cannot be async

// ⚠️ Allocation dynamique complexe (warning)
@gpu
void bad4() {
    ArrayList<int> items = new ArrayList<int>();  // W0020 : dynamic alloc in GPU
}
```

### Ce qui est AUTORISÉ

```axle
// ✅ Computation pure
@gpu
int compute(int x, int y) {
    return x * x + y * y;
}

// ✅ Accès tableaux (via pointeurs)
@gpu
void doubleAll(ptr<int> array, int len) {
    for (int i in 0..len) {
        array[i] = array[i] * 2;
    }
}

// ✅ Appels à d'autres @gpu functions
@gpu
int helper(int x) { return x * 2; }

@gpu
int compute2(int x) {
    return helper(x) + helper(x + 1);
}

// ✅ Arithmétique, conditions, boucles
@gpu
float dotProduct(ptr<float> a, ptr<float> b, int n) {
    float sum = 0.0;
    for (int i in 0..n) {
        sum += a[i] * b[i];
    }
    return sum;
}
```

---

## 11. Exemples Complets

### 11.1 Multiplication matricielle

```axle
import { gpu_enqueue } from "std/gpu";

@gpu
void matMul(ptr<float> A, ptr<float> B, ptr<float> C, int N) {
    for (int i in 0..N) {
        for (int j in 0..N) {
            float sum = 0.0;
            for (int k in 0..N) {
                sum += A[i * N + k] * B[k * N + j];
            }
            C[i * N + j] = sum;
        }
    }
}

void main() {
    final int N = 512;
    final long size = N * N;

    ptr<float>? A = malloc<float>(size);
    ptr<float>? B = malloc<float>(size);
    ptr<float>? C = malloc<float>(size);
    defer free(A);
    defer free(B);
    defer free(C);

    initMatrix(A, size);
    initMatrix(B, size);

    // Synchrone (simple)
    matMul(A, B, C, N);
    print("Sync matmul done");

    // Asynchrone (CPU peut faire autre chose)
    Future<void> task = gpu_enqueue(matMul, A, B, C, N);
    doOtherCpuWork();
    task.get();
    print("Async matmul done");
}
```

### 11.2 Traitement d'images en batch

```axle
import { gpu_enqueue } from "std/gpu";

@gpu
void gaussianBlur(ptr<byte> pixels, int width, int height, float sigma) {
    // Gaussian blur kernel
    for (int y in 0..height) {
        for (int x in 0..width) {
            // Calculer le blur pour ce pixel
            float sum = 0.0;
            for (int dy in -3..4) {
                for (int dx in -3..4) {
                    int nx = x + dx;
                    int ny = y + dy;
                    if (nx >= 0 && nx < width && ny >= 0 && ny < height) {
                        sum += pixels[ny * width + nx] * gaussianWeight(dx, dy, sigma);
                    }
                }
            }
            pixels[y * width + x] = sum as byte;
        }
    }
}

void processBatch(ArrayList<string> imagePaths) {
    ArrayList<ptr<byte>?> images = new ArrayList<ptr<byte>?>();
    ArrayList<Future<void>> futures = new ArrayList<Future<void>>();

    // Charger et enqueue toutes les images
    for (string path of imagePaths) {
        ptr<byte>? img = loadImageFromDisk(path);
        images.add(img);
        futures.add(gpu_enqueue(gaussianBlur, img, 1920, 1080, 2.0));
    }

    // Attendre toutes les tâches
    for (Future<void> f of futures) {
        f.get();
    }

    // Sauvegarder les résultats
    for (long i in 0..images.size()) {
        saveImage(images.get(i), imagePaths.get(i) + ".blurred.png");
    }

    // Libérer
    for (ptr<byte>? img of images) {
        if (img != null) free(img);
    }
}
```

---

## 12. Checklist d'Implémentation

### Phase 1 : Lexer + Parser + AST
- [ ] Annotations `@gpu` parsées dans `parse_annotations()`
- [ ] `FunctionDecl.is_gpu: bool` dans l'AST
- [ ] `GpuCallKind` dans l'AST pour sync vs async
- [ ] Tests parser : `@gpu void foo() {}` → AST correct

### Phase 2 : Sémantique
- [ ] Validation : `@gpu` + `async` → E0280
- [ ] Validation : I/O dans `@gpu` → E0281
- [ ] Validation : récursion dans `@gpu` → E0282
- [ ] `gpu_enqueue(fn, args)` type-checked : fn doit être `@gpu`
- [ ] Tests sémantique

### Phase 3 : Codegen
- [ ] Constantes ABI dans `axle_common::abi` (ABI_GPU_LAUNCH, etc.)
- [ ] Wrapper synchrone : appel direct → `__axle_gpu_launch` + `__axle_gpu_wait`
- [ ] Wrapper asynchrone : `gpu_enqueue` → `__axle_gpu_enqueue` → `Future<void>`
- [ ] Compilation du kernel GPU vers bitcode PTX/GCN/SPIR-V séparé
- [ ] Embedding du bitcode dans le binaire final (section `.rodata`)
- [ ] Tests codegen basiques

### Phase 4 : Runtime
- [ ] `GpuQueue` (FIFO thread-safe)
- [ ] GPU worker thread unique
- [ ] `__axle_gpu_launch` + `__axle_gpu_wait` (sync)
- [ ] `__axle_gpu_enqueue` (async, retourne Future handle)
- [ ] Détection GPU (NVIDIA / AMD / OpenCL / None)
- [ ] Chargement du bon kernel selon le GPU détecté
- [ ] Fallback CPU si aucun GPU
- [ ] Tests runtime

### Phase 5 : Fat Binary + Multi-GPU
- [ ] Compiler vers les 3 targets GPU (PTX, GCN, SPIR-V) en même temps
- [ ] Embedder les 3 bitcodes dans le binaire
- [ ] Détection et chargement dynamique au runtime
- [ ] `axle build --gpu nvidia|amd|opencl|all|none`

### Phase 6 : Benchmarks
- [ ] Benchmark sync vs async (10 tasks)
- [ ] Benchmark CPU/GPU en parallèle
- [ ] Stress test : 100+ GPU tasks concurrentes
- [ ] Comparaison NVIDIA vs AMD vs OpenCL sur la même workload

---

## 13. Critères de Validation

- [ ] `@gpu void foo()` compile sans erreur
- [ ] Appel direct `foo(args)` : CPU bloque jusqu'à la fin du kernel
- [ ] `gpu_enqueue(foo, args)` : retourne `Future<void>` immédiatement
- [ ] `task.get()` attend et retourne quand le kernel est terminé
- [ ] `@gpu async void bad()` → E0280
- [ ] `@gpu void bad() { print("x"); }` → E0281
- [ ] `@gpu int bad(int n) { return bad(n-1); }` → E0282
- [ ] Fallback CPU si `--no-gpu` ou aucun GPU détecté
- [ ] Fat binary contient PTX + GCN + SPIR-V si `--gpu all`
- [ ] Benchmark : 10 gpu_enqueue < 1ms CPU overhead total
- [ ] 100 GPU tasks concurrentes sans crash ni deadlock
