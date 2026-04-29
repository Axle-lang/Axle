# Axle — Audit Optimisation du User Time

> **Contexte** : bench `hyperfine --runs 500` → Axle 140.9ms vs C++ heap 105.9ms  
> **System time** : 26.9ms (Axle) vs 0.8ms (C++) → cause : malloc excessif (voir audit principal)  
> **User time** : 113.8ms (Axle) vs 105.0ms (C++) → sujet de ce document

---

## Le pipeline réel d'Axle aujourd'hui

```
HIR → LLVM IR brut → TargetMachine(O2 backend) → .o
               ↑
      ZÉRO passe IR ici
```

Découvert dans `axle_codegen/src/binary/object.rs` :

```rust
let target_machine = target.create_target_machine(
    &target_triple,
    GENERIC_CPU,               // "generic" — pas le CPU réel
    "",                        // zéro features (pas d'AVX2, SSE4, rien)
    OptimizationLevel::Default, // O2 backend seulement
    ...
);
```

Et dans `compiler.rs` : **aucun `PassManager`, aucune passe d'optimisation IR**.

Pour comparaison, `clang -O2` fait :
1. Passes IR (inlining, mem2reg, LICM, instcombine…)
2. Backend O2 (instruction selection, register allocation)

Axle ne fait que le point 2.

---

## Les 4 sources de User time évitables

### 1. Pas de `mem2reg` — toutes les variables locales passent par la mémoire

Sans `mem2reg`, chaque `let i : i32 = 0` reste un `alloca` avec des vrais `load`/`store` à chaque itération de boucle, au lieu d'un registre CPU.

```llvm
; IR produit aujourd'hui
%i.alloca = alloca i32
store i32 0, ptr %i.alloca
loop:
  %i.val = load i32, ptr %i.alloca    ← load à chaque itération
  %next  = add i32 %i.val, 1
  store i32 %next, ptr %i.alloca      ← store à chaque itération
  br label %loop

; Après mem2reg
loop:
  %i = phi i32 [ 0, %entry ], [ %next, %loop ]
  %next = add i32 %i, 1
  br label %loop
```

Le benchmark a 3 à 5 variables locales par boucle, sur 10M itérations. Ce sont autant de load/store totalement évitables.

---

### 2. Pas d'inlining — chaque appel trivial est un vrai call

`add(a, b)`, `multiply(a, b)`, `manhattan(p)`, `accumulate(acc, val)` sont tous de vrais appels de fonction. Chaque call dans une tight loop implique : sauvegarde de registres, branchement, restauration.

```llvm
; Test 1 — 10M itérations, deux calls par tour
call i32 @add(i32 %local_a, i32 %i)
call i32 @multiply(i32 %local_b, i32 2)

; Après inlining
%local_b = add i32 %local_a, %i
%local_c = mul i32 %local_b, 2
```

---

### 3. `emit_memset_zero` redondant avant chaque constructeur

Dans `axle_codegen/src/hir_codegen/allocation.rs`, `build_alloc` zero-initialise **toujours** le struct avant d'appeler le constructeur :

```rust
AllocKind::Heap | AllocKind::Stack => {
    cg.emit_memset_zero(p, st)?;   // ← écrit tous les champs à 0
    invoke_ctor(cg, ty, ptr, args)?; // ← constructeur réécrit tous les champs
}
```

Pour `new Point(n, n*n)`, le constructeur écrit `this.x` et `this.y` — les 8 bytes zéro-initialisés sont **immédiatement écrasés**. Sur 3 millions d'allocations dans le benchmark, c'est 24 MB d'écritures inutiles qui polluent le cache L1/L2.

---

### 4. CPU `"generic"` — pas d'instructions natives

```rust
// object.rs
const GENERIC_CPU: &str = "generic";
```

LLVM cible le plus petit dénominateur commun. Aucun AVX2, aucun SSE4.2. Les boucles simples sur des tableaux d'entiers, qui pourraient traiter 8 `i32` en parallèle avec des registres `ymm`, n'en traitent qu'un à la fois.

---

## Gains estimés

| Fix | Fichier(s) | Effort | Gain User time |
|---|---|---|---|
| Passes IR : `mem2reg` + inlining + `instcombine` | `compiler.rs` | ~2h | **−40 à −60ms** |
| `"generic"` → `"native"` | `object.rs` | 5 min | −5 à −15ms |
| Supprimer `emit_memset_zero` si ctor couvre tous les champs | `allocation.rs` + sema | ~1j | −3 à −8ms |
| Escape analysis fix (malloc userspace overhead) | `escape.rs` | ~2h | −5ms |

**Potentiel total : 113ms → ~35–65ms**, soit passer sous C++ à 105ms avec un écart confortable.

---

## Le fix principal — ajouter les passes IR

`compiler.rs`, avant `module_to_binary` :

```rust
use inkwell::passes::PassManager;

fn run_optimization_passes(module: &Module) {
    let pm = PassManager::create(());

    // Fondamentaux
    pm.add_promote_memory_to_register_pass(); // mem2reg
    pm.add_instruction_combining_pass();       // instcombine
    pm.add_reassociate_pass();

    // Inlining
    pm.add_function_inlining_pass();

    // Loops
    pm.add_licm_pass();          // loop-invariant code motion
    pm.add_loop_unroll_pass();

    // Cleanup
    pm.add_dead_store_elimination_pass();
    pm.add_cfg_simplification_pass();

    pm.run_on(module);
}
```

Et dans `object.rs` :

```rust
// Avant
const GENERIC_CPU: &str = "generic";

// Après
let cpu = inkwell::targets::TargetMachine::get_host_cpu_name();
let features = inkwell::targets::TargetMachine::get_host_cpu_features();
```

---

## Résumé

Le User time d'Axle n'est pas un problème de codegen LLVM — l'IR produit est structurellement correct. C'est un problème de **passes manquantes** : le compilateur génère de l'IR non optimisé et confie tout le travail au backend TargetMachine, qui n'a pas la vue globale nécessaire pour inliner, promouvoir les allocas en registres, ou exploiter les instructions natives du CPU.
