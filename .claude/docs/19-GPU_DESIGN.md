# GPU Support Design Document (Revised)

## Vue d'ensemble

Support natif GPU avec deux modes simples :
1. **Synchrone (bloquant)** : Appel direct de fonction GPU
2. **Asynchrone (non-bloquant)** : Via `gpu_enqueue()` + GPU worker thread

**Philosophie clé** : Utilise les primitives existantes d'Axle (spawn, Future, await) sans sur-complexifier.

---

## 1. Architecture générale

### 1.1 Flux de compilation et exécution

```
Source code (.axle)
    ├─ @gpu func matrix_multiply(...)
    └─ func main()
        ↓
Compilateur Axle
    ├─ Parse @gpu annotation
    ├─ Codegen : GPU function
    │   ├─ Sync version : direct launch + wait
    │   └─ Async version : gpu_enqueue() wrapper
    └─ Génère LLVM IR
        ↓
LLVM (llc)
    ├─ -march=x86-64      → CPU code
    ├─ -march=nvptx64     → NVIDIA PTX
    ├─ -march=amdgcn      → AMD GCN
    └─ -march=spirv       → OpenCL SPIR-V
        ↓
Linker (lld)
    ├─ Lie CPU object + GPU binaires (Fat Binary)
    └─ Lie avec axle_runtime (GPU queue support)
        ↓
Exécutable (.exe)
    ├─ CPU code
    ├─ GPU kernels (PTX, GCN, SPIR-V)
    └─ Runtime GPU worker thread
```

### 1.2 Composants clés

```
Program Axle
    │
    ├── CPU Code (user)
    │
    ├── @gpu Functions (kernel)
    │
    └── axle_runtime
        ├── GPU Queue (FIFO, thread-safe)
        ├── GPU Worker Thread (unique, dédié)
        ├── GPU Task (kernel_fn + args + future)
        └── Future<void> (notification)
```

---

## 2. Syntaxe

### 2.1 Déclaration de fonction GPU

```java
// Simple GPU function
@gpu
func void matrix_multiply(float* A, float* B, float* C, int N) {
  // GPU kernel code
  // Pure computation, no I/O
}

// GPU function avec plusieurs paramètres
@gpu
func void process_image(
  uint8* pixels,
  int width,
  int height,
  float blur_strength
) {
  // Image processing on GPU
}

// GPU function avec retour
@gpu
func int calculate_norm(float* vector, int len) {
  // Calculation on GPU
  return norm_value;
}
```

### 2.2 Appel synchrone (bloquant)

```java
func void main() {
  float* A = allocate(1024 * 1024);
  float* B = allocate(1024 * 1024);
  float* C = allocate(1024 * 1024);
  
  // Lance GPU kernel directement
  // CPU BLOQUE jusqu'au résultat
  matrix_multiply(A, B, C, 1024);
  
  println("GPU computation done");
}
```

**Timeline** :
```
CPU : matrix_multiply(A, B, C, 1024)
      ↓
GPU : Launch kernel
      ↓
CPU : BLOQUE (attend GPU)
      ↓
GPU : Calcule...
      ↓
GPU : Fini
      ↓
CPU : Reprend, continue
```

### 2.3 Appel asynchrone (non-bloquant)

```java
func void main() {
  float* A = allocate(1024 * 1024);
  float* B = allocate(1024 * 1024);
  float* C = allocate(1024 * 1024);
  
  // Enqueue dans GPU queue (ne bloque pas)
  // Retourne Future<void> immédiatement
  Future<void> task = gpu_enqueue(matrix_multiply, A, B, C, 1024);
  
  println("GPU task queued, not blocked");
  
  // CPU peut faire autre chose
  do_cpu_work();
  
  // Attendre GPU si besoin
  task.await();
  
  println("GPU computation done");
}
```

**Timeline** :
```
CPU : gpu_enqueue(matrix_multiply, A, B, C, 1024)
      ↓
      Ajoute task à GPU queue
      ↓
      Retourne Future<void> immédiatement
      ↓
CPU : Continue (ne bloque pas)
      ├─ println("GPU task queued...")
      ├─ do_cpu_work()
      │
GPU : Worker thread
      ├─ Pop task from queue
      ├─ Launch kernel
      ├─ Attendre GPU
      ├─ Notifier Future
      │
CPU : task.await()
      ├─ Si GPU pas fini : attend
      ├─ Si GPU fini : retour immédiat
      ↓
CPU : Continue
```

### 2.4 Multiple GPU tasks concurrents

```java
func void process_images() {
  uint8* img1 = load_image("photo1.png");
  uint8* img2 = load_image("photo2.png");
  uint8* img3 = load_image("photo3.png");
  
  // Enqueue 3 GPU tasks
  Future<void> t1 = gpu_enqueue(blur, img1, w, h);
  Future<void> t2 = gpu_enqueue(blur, img2, w, h);
  Future<void> t3 = gpu_enqueue(blur, img3, w, h);
  
  println("All 3 GPU tasks queued");
  
  // Attendre tous les 3
  t1.await();
  t2.await();
  t3.await();
  
  println("All GPU tasks done");
}
```

**Timeline** :
```
t=0ms    : Enqueue task 1, 2, 3
          GPU queue = [task1, task2, task3]
          
t=1ms    : CPU continues
          GPU worker : Pop task 1, launch on GPU
          
t=2ms    : GPU worker : Pop task 2, wait for GPU 1
          (Si GPU has multiple tasks in flight, parallelize)
          
t=100ms  : GPU task 1 done
          GPU worker : Pop task 3
          
t=150ms  : GPU task 2 done
t=200ms  : GPU task 3 done
          
t=201ms  : CPU t1.await() returns (already done)
          CPU t2.await() returns
          CPU t3.await() returns
          
Total : ~200ms (vs 300ms si sequential)
```

---

## 3. Cibles GPU supportées

### 3.1 NVIDIA (CUDA)

```bash
# Compilation
llc -march=nvptx64 program.ll -o program.ptx

# Résultat : PTX (Parallel Thread Execution)
# Format : assembly pour NVIDIA GPUs
```

**Architectures supportées** :
- Kepler, Maxwell, Pascal, Volta, Ampere, Ada

**Runtime** : CUDA SDK, NVIDIA CUDA Toolkit

### 3.2 AMD (HIP/ROCm)

```bash
# Compilation
llc -march=amdgcn program.ll -o program.asm

# Résultat : GCN assembly (AMD GPU instruction set)
```

**Architectures supportées** :
- Polaris, Vega, RDNA, RDNA 2

**Runtime** : ROCm, HIP runtime

### 3.3 OpenCL (Cross-vendor)

```bash
# Compilation
llc -march=spirv program.ll -o program.spv

# Résultat : SPIR-V (Khronos standard)
```

**Supported devices** :
- Tout device OpenCL (NVIDIA, AMD, Intel, Apple, etc.)
- Fallback CPU (tous les systèmes)

**Runtime** : OpenCL runtime

---

## 4. Implémentation du compilateur

### 4.1 Parser : Annotation @gpu

```cpp
// Dans le parser
struct Function {
    std::string name;
    std::string return_type;
    std::vector<Parameter> parameters;
    std::string body;
    bool is_gpu = false;  // @gpu annotation
    std::vector<std::string> annotations;
};

Function* parseFunction() {
    Function* func = new Function();
    
    // Chercher les annotations
    while (match("@")) {
        std::string annotation = parseIdentifier();
        func->annotations.push_back(annotation);
        
        if (annotation == "gpu") {
            func->is_gpu = true;
        }
    }
    
    // Parser le reste (async, name, params, body)
    // ...
    
    return func;
}
```

### 4.2 Codegen : Version synchrone

```cpp
void codegenGPUFunction(Function* func) {
    if (!func->is_gpu) return;
    
    // Générer LLVM IR pour GPU (identique CPU et GPU)
    std::string kernel_ir = generateLLVMIR(func);
    
    // Wrapper synchrone (le code que l'utilisateur appelle)
    std::string wrapper = R"(
        define %return_type @%s(%params%) {
            ; Direct GPU launch
            %task = alloca GPUTask
            
            ; Copier args dans task
            store %args% into %task
            
            ; Launch sur GPU
            call void @__axle_gpu_launch(ptr %task)
            
            ; Attendre GPU
            call void @__axle_gpu_wait()
            
            ; Retourner résultat
            %result = load %task.result
            ret %return_type %result
        }
    )";
    
    // Remplacer placeholders
    wrapper = format(wrapper, func->name, func->return_type, ...);
    
    emitLLVMIR(wrapper);
}
```

### 4.3 Codegen : Wrapper asynchrone (gpu_enqueue)

```cpp
void codegenGPUEnqueueWrapper(Function* func) {
    if (!func->is_gpu) return;
    
    // Générer un wrapper pour gpu_enqueue
    // L'utilisateur appelle : gpu_enqueue(matrix_multiply, A, B, C, 1024)
    
    std::string enqueue_fn = R"(
        define ptr @gpu_enqueue_%s(%params_types% %params%) {
            ; Créer GPU task
            %task = call ptr @__axle_gpu_task_new()
            
            ; Stocker kernel function pointer
            %kernel_ptr = @%s
            call void @__axle_gpu_task_set_kernel(ptr %task, ptr %kernel_ptr)
            
            ; Stocker arguments
            %args = alloca {%param_types%}
            store %params% into %args
            call void @__axle_gpu_task_set_args(ptr %task, ptr %args, i64 %args_size%)
            
            ; Enqueue dans la GPU queue
            %future = call ptr @__axle_gpu_enqueue(ptr %task)
            
            ; Retourner Future immédiatement
            ret ptr %future
        }
    )";
    
    enqueue_fn = format(enqueue_fn, 
        func->name, 
        func->name,
        ...);
    
    emitLLVMIR(enqueue_fn);
}
```

### 4.4 Sémantique : Restrictions GPU

```cpp
// Dans le semantic analyzer
void validateGPUFunction(Function* func) {
    if (!func->is_gpu) return;
    
    for (auto stmt : walkAST(func->body)) {
        // ❌ Interdire I/O
        if (isIOCall(stmt)) {
            error("GPU functions cannot use I/O (println, file operations, etc)");
        }
        
        // ❌ Interdire récursion
        if (hasRecursiveCall(stmt, func->name)) {
            error("GPU functions cannot be recursive");
        }
        
        // ❌ Interdire allocation dynamique complexe
        if (hasDynamicAllocation(stmt)) {
            warning("GPU functions should avoid dynamic allocation");
        }
    }
}
```

---

## 5. Runtime GPU

### 5.1 GPU Queue et Worker Thread

```cpp
// Dans axle_runtime/gpu.h

#include <queue>
#include <mutex>
#include <condition_variable>
#include <thread>

struct GPUTask {
    void* kernel_fn;          // Pointeur vers la kernel function
    void* args;               // Arguments
    size_t args_size;
    Future* future;           // Future pour notification
    void* result;             // Résultat après exécution
};

struct GPUQueue {
    std::queue<GPUTask*> tasks;
    std::mutex lock;
    std::condition_variable cv;
    std::atomic<bool> running = true;
    
    void push(GPUTask* task) {
        {
            std::unique_lock<std::mutex> guard(lock);
            tasks.push(task);
        }
        cv.notify_one();
    }
    
    GPUTask* pop() {
        std::unique_lock<std::mutex> guard(lock);
        cv.wait(guard, [this] { return !tasks.empty() || !running; });
        
        if (tasks.empty()) return nullptr;
        
        GPUTask* task = tasks.front();
        tasks.pop();
        return task;
    }
    
    void shutdown() {
        {
            std::unique_lock<std::mutex> guard(lock);
            running = false;
        }
        cv.notify_all();
    }
};

// Global GPU queue
static GPUQueue GPU_QUEUE;

// GPU worker thread (unique, dédié)
void gpu_worker_loop() {
    while (true) {
        GPUTask* task = GPU_QUEUE.pop();
        
        if (!task) break;  // Shutdown
        
        try {
            // Lancer le kernel sur GPU
            launch_gpu_kernel(task->kernel_fn, task->args, task->args_size);
            
            // Attendre que GPU finisse
            gpu_synchronize();
            
            // Récupérer résultat
            task->result = get_gpu_result();
            
            // Notifier Future
            task->future->notify_done();
        }
        catch (std::exception& e) {
            task->future->notify_error(e);
        }
        
        delete task;
    }
}

// Lancer le GPU worker thread au startup
void gpu_runtime_init() {
    std::thread worker(gpu_worker_loop);
    worker.detach();
}
```

### 5.2 API C pour gpu_enqueue

```cpp
// Dans axle_runtime/gpu_api.cpp

#[no_mangle]
extern "C" void __axle_gpu_runtime_init() {
    gpu_runtime_init();
}

#[no_mangle]
extern "C" void* __axle_gpu_task_new() {
    return new GPUTask();
}

#[no_mangle]
extern "C" void __axle_gpu_task_set_kernel(void* task_ptr, void* kernel_fn) {
    GPUTask* task = static_cast<GPUTask*>(task_ptr);
    task->kernel_fn = kernel_fn;
}

#[no_mangle]
extern "C" void __axle_gpu_task_set_args(void* task_ptr, void* args, uint64_t size) {
    GPUTask* task = static_cast<GPUTask*>(task_ptr);
    task->args = malloc(size);
    memcpy(task->args, args, size);
    task->args_size = size;
}

#[no_mangle]
extern "C" void* __axle_gpu_enqueue(void* task_ptr) {
    GPUTask* task = static_cast<GPUTask*>(task_ptr);
    
    // Créer un Future pour cette task
    Future* future = new Future();
    task->future = future;
    
    // Enqueue dans la GPU queue
    GPU_QUEUE.push(task);
    
    // Retourner le Future immédiatement
    return future;
}

#[no_mangle]
extern "C" void __axle_gpu_launch(void* task_ptr) {
    GPUTask* task = static_cast<GPUTask*>(task_ptr);
    
    // Lancer directement sur GPU (bloquant)
    launch_gpu_kernel(task->kernel_fn, task->args, task->args_size);
    gpu_synchronize();
}

#[no_mangle]
extern "C" void __axle_gpu_wait() {
    gpu_synchronize();
}

#[no_mangle]
extern "C" void __axle_gpu_runtime_shutdown() {
    GPU_QUEUE.shutdown();
}
```

---

## 6. Comparaison : Sync vs Async GPU

| Aspect | Synchrone | Asynchrone |
|--------|-----------|-----------|
| **Syntax** | `matrix_multiply(A, B, C, N)` | `gpu_enqueue(matrix_multiply, A, B, C, N)` |
| **Bloque CPU ?** | ✅ OUI | ❌ NON |
| **Retour** | Résultat direct | `Future<T>` |
| **Attendre** | Immédiat (bloqué) | `.await()` optionnel |
| **Concurrence** | Aucune | GPU worker manage |
| **Memory** | Stack (fonction) | Heap (task) |
| **Quand l'utiliser** | Besoin résultat tout de suite | Résultat plus tard |
| **Perf (1 task)** | Direct | +1ms overhead |
| **Perf (100 tasks)** | CPU bloqué 100x | CPU continue, GPU parallelize |

---

## 7. Exemples complets

### 7.1 Matrix Multiplication

```java
@gpu
func void matrix_multiply(float* A, float* B, float* C, int N) {
  // Matrix multiply on GPU
  // C = A * B (N x N matrices)
}

// Synchrone
func void test_sync() {
  float* A = allocate(1024 * 1024);
  float* B = allocate(1024 * 1024);
  float* C = allocate(1024 * 1024);
  
  matrix_multiply(A, B, C, 1024);  // Bloque
  
  println("Sync done");
}

// Asynchrone
func void test_async() {
  float* A = allocate(1024 * 1024);
  float* B = allocate(1024 * 1024);
  float* C = allocate(1024 * 1024);
  
  Future<void> task = gpu_enqueue(matrix_multiply, A, B, C, 1024);
  
  println("Async task queued");
  do_cpu_work();
  
  task.await();  // Attendre si besoin
  println("Async done");
}
```

### 7.2 Image Blur (Multiple GPU tasks)

```java
@gpu
func void blur_image(uint8* pixels, int width, int height, float strength) {
  // Gaussian blur on GPU
}

func void process_batch() {
  uint8* img1 = load_image("photo1.png");
  uint8* img2 = load_image("photo2.png");
  uint8* img3 = load_image("photo3.png");
  
  // Synchrone : 3 * 1 seconde = 3 secondes
  blur_image(img1, w, h, 5.0);
  blur_image(img2, w, h, 5.0);
  blur_image(img3, w, h, 5.0);
  println("Sync done (3s)");
  
  // Asynchrone : ~1 seconde (GPU parallelize)
  Future<void> t1 = gpu_enqueue(blur_image, img1, w, h, 5.0);
  Future<void> t2 = gpu_enqueue(blur_image, img2, w, h, 5.0);
  Future<void> t3 = gpu_enqueue(blur_image, img3, w, h, 5.0);
  
  t1.await();
  t2.await();
  t3.await();
  println("Async done (1s)");
}
```

### 7.3 GPU + CPU Parallelism

```java
@gpu
func void gpu_compute(float* data, int N) {
  // Heavy GPU computation
}

func void cpu_work() {
  // CPU stuff
  int sum = 0;
  for (int i = 0; i < 1000000; i++) {
    sum += i;
  }
  println("CPU work done: " + sum);
}

func void main() {
  float* data = allocate(1000000);
  
  // Lancer GPU en arrière-plan
  Future<void> gpu_task = gpu_enqueue(gpu_compute, data, 1000000);
  
  // CPU continue en parallèle
  cpu_work();
  
  // Synchroniser si besoin
  gpu_task.await();
  
  println("GPU and CPU work complete");
}
```

---

## 8. Architecture Fat Binary

```
program.exe
├── CPU code (x86-64, ARM, etc.)
├── GPU NVIDIA kernel (PTX)
├── GPU AMD kernel (GCN)
├── GPU OpenCL kernel (SPIR-V)
└── Runtime
    ├── GPU Queue
    ├── GPU Worker Thread
    ├── Kernel loader
    └── Device detection
```

### Runtime détecte GPU et charge la bonne version

```cpp
enum GPUType {
    GPU_NONE,
    GPU_NVIDIA,
    GPU_AMD,
    GPU_OPENCL,
};

GPUType detect_gpu() {
    if (cudaGetDeviceCount() > 0) return GPU_NVIDIA;
    if (has_rocm_devices()) return GPU_AMD;
    if (has_opencl_devices()) return GPU_OPENCL;
    return GPU_NONE;
}

void load_kernels(GPUType type) {
    switch (type) {
        case GPU_NVIDIA:
            load_nvidia_kernels();
            break;
        case GPU_AMD:
            load_amd_kernels();
            break;
        case GPU_OPENCL:
            load_opencl_kernels();
            break;
        default:
            // Fallback CPU
            break;
    }
}
```

---

## 9. Checklist implémentation

### Phase 1 : Lexer + Parser
- [ ] Ajouter token `@gpu`
- [ ] Parser les annotations de fonction
- [ ] Mettre à jour AST avec `is_gpu` flag
- [ ] Tests parser

### Phase 2 : Sémantique
- [ ] Valider restrictions GPU (no I/O, no recursion)
- [ ] Ajouter validation `@gpu` functions
- [ ] Tests sémantique

### Phase 3 : Codegen
- [ ] Générer version synchrone (direct launch + wait)
- [ ] Générer wrapper gpu_enqueue
- [ ] LLVM IR pour appel GPU sync
- [ ] LLVM IR pour appel gpu_enqueue
- [ ] Tests codegen basiques

### Phase 4 : Runtime GPU
- [ ] Implémenter GPUQueue
- [ ] Implémenter GPU worker thread
- [ ] Implémenter `__axle_gpu_enqueue()`
- [ ] Implémenter `__axle_gpu_launch()`
- [ ] Tests runtime basiques

### Phase 5 : Détection + Multi-GPU
- [ ] Détecter GPU (NVIDIA, AMD, OpenCL)
- [ ] Charger Fat Binary
- [ ] Tests multi-GPU

### Phase 6 : Benchmarks + Optimization
- [ ] Benchmark : sync vs async
- [ ] Benchmark : CPU/GPU parallelism
- [ ] Optimiser allocations
- [ ] Tests stress (100+ GPU tasks)

---

## 10. Performance Characteristics

### Scenario : 100 concurrent GPU tasks

```
Synchrone (100 appels directs) :
├─ Task 1 : GPU launch + wait → 1s
├─ Task 2 : GPU launch + wait → 1s
├─ Task 3 : GPU launch + wait → 1s
...
└─ Task 100 : GPU launch + wait → 1s
Total : ~100 secondes ⏱️

Asynchrone (100 gpu_enqueue) :
├─ t=0-1ms   : Enqueue 100 tasks
├─ t=1-1000ms: GPU worker processes queue
│            (Si GPU peut handle parallel : ~1s total)
│            (Si GPU sequential : ~100s total)
├─ t=1s+     : All awaits return
└─ Total : ~1-100 secondes (dépend GPU)
```

**Avantage async** :
- ✅ CPU ne bloque pas
- ✅ GPU peut paralléliser si capable
- ✅ Scaling meilleur pour I/O-GPU parallèle

---

## 11. Restrictions et limitations

### 11.1 GPU functions ne peuvent PAS avoir :

```java
// ❌ I/O operations
@gpu
func void bad_gpu() {
  println("Hello");  // ERROR
  file.write(data);  // ERROR
}

// ❌ Recursion
@gpu
func int recursive(int n) {
  if (n <= 0) return 1;
  return n * recursive(n - 1);  // ERROR
}

// ❌ Complex dynamic allocation
@gpu
func void bad_alloc() {
  List<int> items = new List<>();  // WARNING/ERROR
}
```

### 11.2 GPU functions peuvent avoir :

```java
// ✅ Pure computation
@gpu
func int compute(int x, int y) {
  return x * x + y * y;
}

// ✅ Array/struct access
@gpu
func void process(int* array, int len) {
  for (int i = 0; i < len; i++) {
    array[i] = array[i] * 2;
  }
}

// ✅ Function calls (to other @gpu functions)
@gpu
func int helper(int x) { return x * 2; }

@gpu
func int compute(int x) {
  return helper(x) + helper(x);
}
```

---

## 12. Migration Guide

### Existing Code (Unchanged)

```java
// Spawn toujours pour CPU-bound work
Future<int> result = spawn heavyComputation(1000);
result.await();
```

### New GPU Code

```java
// @gpu pour GPU-bound work

// Sync (simple)
@gpu
func void matrix_mult(float* A, float* B, float* C, int N) { ... }
matrix_mult(A, B, C, 1024);  // Direct call

// Async (parallel)
Future<void> task = gpu_enqueue(matrix_mult, A, B, C, 1024);
task.await();
```

### Backward Compatibility

- ✅ Existing `spawn` still works (thread pool)
- ✅ New `@gpu` uses GPU queue
- ✅ No breaking changes
- ✅ Opt-in feature

---

## 13. FAQ

**Q: Pourquoi pas utiliser `spawn` pour GPU async ?**
A: `spawn` crée un thread (2 MB). GPU queue est plus efficace (1 KB per task).

**Q: Puis-je avoir plusieurs GPU workers ?**
A: Actuellement non (1 GPU worker). Pourrait être optimisé plus tard.

**Q: Qu'est-ce qui se passe si je lance plus de tasks que le GPU peut handle ?**
A: GPU queue les stocke, GPU worker les traite séquentiellement.

**Q: Peut-on utiliser async/await avec GPU ?**
A: Oui, via `gpu_enqueue()` retournant `Future<T>`, puis `.await()`.

**Q: Performance overhead de gpu_enqueue vs sync ?**
A: ~1ms overhead (task allocation + queue). Compensé si CPU/GPU parallèle.

**Q: Quel est le maximum de GPU tasks concurrents ?**
A: Limité par mémoire heap. Typiquement 10k+ sans problème.

---

## 14. References

### LLVM GPU Backend
- LLVM PTX Backend: https://llvm.org/docs/NVPTXUsage/
- LLVM AMDGPU Backend: https://llvm.org/docs/AMDGPUUsage/
- LLVM SPIRV Target: https://github.com/KhronosGroup/LLVM-SPIRV

### NVIDIA CUDA
- CUDA Runtime API: https://docs.nvidia.com/cuda/cuda-runtime-api/
- PTX ISA: https://docs.nvidia.com/cuda/parallel-thread-execution/

### AMD HIP/ROCm
- HIP Programming Guide: https://rocmdocs.amd.com/
- ROCm Compiler: https://github.com/RadeonOpenCompute/ROCm

### OpenCL / SPIR-V
- OpenCL: https://www.khronos.org/opencl/
- SPIR-V: https://www.khronos.org/spir/

---

## Conclusion

**Design simple et efficace** :
- `@gpu` annotate une GPU function
- Appel direct → synchrone (bloque)
- `gpu_enqueue()` → asynchrone (non-bloque)
- GPU worker thread gère la queue
- Zéro overhead pour sync
- Minimal overhead pour async

**Next steps** :
1. Implémenter parser + lexer
2. Valider sémantique
3. Codegen sync + async
4. Runtime GPU queue
5. Tests + benchmarks

🚀
