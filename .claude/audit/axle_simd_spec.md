# Axle — Spec SIMD & Auto-Vectorisation

> **Objectif** : rendre les boucles Axle aussi rapides que
> possible automatiquement, avec une syntaxe cohérente avec le
> reste du langage.
> **Principe** : zéro complexité pour le cas courant, puissance
> progressive pour les cas avancés.

---

## Statut

Niveaux 0, 1, 2, 4 livrés (cf. `git log` — `61fbbb9` porte la
spec intégrale ; chercher `@vectorize` / `noalias` /
`SimdCapabilities` / `host_simd_capabilities`).

**Niveau 3 — phase 3a livrée :**
- `HirType::Vec { elem, lanes }` ajouté (`axle_hir::ty`).
- Codegen lower `Vec` → `<lanes x elem>` LLVM (`hir_codegen::types`).
- Sema parse les noms `f32x8` / `i32x4` / … en `HirType::Vec`
  (helper `parse_simd_vec_name` dans `hir_builder::types`).
  Couvre 64-, 128-, 256-, 512-bit shapes.
- Code d'erreur `E0290` (vec hors contexte numérique) ajouté ;
  `E0293` réutilisé pour load undersized array.
- Helper codegen `vector_builtin::fma::emit_llvm_fma` émet
  `llvm.fma.vNf{32,64}` comme intrinsic LLVM pour les shapes sans
  kernel runtime (review pass 3 a absorbé l'ancien
  `simd::build_vec_fma` ici).
- Labels `LL_VEC_*` centralisés dans `crates/axle_codegen/src/labels.rs`.
- `pretty_type` + LSP `hover::format_type` rendent `Vec { f32, 8 }`
  en `f32x8`.

## Niveau 3 — reste ouvert

### Surface langage encore manquante

Le syntax `f32x8.fma(a, b, c)` / `f32x8.splat(0.0)` /
`f32x8.load(arr, i)` n'est pas encore wiré côté sema (pas de
table de méthodes statiques sur les types primitifs vectoriels).
La machinerie LLVM (intrinsics, lowering type, parsing nom)
est en place ; il manque :

1. Sema dispatch pour `f32x8.method(args)` — soit en passant
   par un nouveau `HirCallTarget::VectorBuiltin { ty, op }`,
   soit en synthétisant des fonctions natives par instantiation.
2. Variantes `BuiltinId::F32x8Fma` / `F32x8Load` / `F32x8Store`
   / `F32x8Splat` / `F32x8Sum` / `F32x8Max` / `F32x8Min`
   / `F32x8Select` / `F32x8Shuffle` — l'enum est extensible.
3. Tests d'intégration sample programs `dot_product.axle` etc.
4. Codegen helpers manquants : `splat` (constant vector + broadcast),
   `load`/`store` (GEP + vector load/store), `sum` (reduce.fadd),
   `max`/`min` (reduce.fmax/fmin), `select` (select on i1 vector),
   `shuffle` (shufflevector).

### Quand l'utiliser

Uniquement pour les kernels vraiment critiques où tu veux
contrôler exactement ce qui est émis. 99% du code n'en a pas
besoin.

### Types disponibles (cible)

```axle
// 128 bits (SSE2 — universel)
i32x4   f32x4   i64x2   f64x2   i16x8   i8x16

// 256 bits (AVX2 — CPUs modernes depuis ~2013)
i32x8   f32x8   i64x4   f64x4   i16x16  i8x32

// 512 bits (AVX-512)
i32x16  f32x16  i64x8   f64x8
```

Tous parsés en `HirType::Vec` par sema. Le codegen lower vers
LLVM `<lanes x elem>` quel que soit la largeur totale ; ce qui
manque côté UX est l'API méthode (point 1 ci-dessus).

### Opérations cibles

```axle
// Construction
let v : f32x8 = f32x8.splat(0.0);
let v : f32x8 = f32x8(1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0);

// Chargement / stockage
let v : f32x8 = f32x8.load(data, i);
f32x8.store(data, i, v);

// Arithmétique
let c : f32x8 = a + b;
let c : f32x8 = a * b;

// FMA (crucial pour les performances)
let c : f32x8 = f32x8.fma(a, b, c);   // a * b + c → vfmadd213ps

// Comparaisons → masque
let mask : i32x8 = a > b;

// Select conditionnel
let result : f32x8 = f32x8.select(mask, a, b);  // vblendvps

// Réductions horizontales
let sum : f32 = v.sum();
let max : f32 = v.max();

// Shuffle
let v2 : f32x8 = v.shuffle([7, 6, 5, 4, 3, 2, 1, 0]);
```

### Exemple — dot product AVX2 manuel

```axle
fn dotProduct(a : f32[], b : f32[], n : i32) : f32 {
    let acc  : f32x8 = f32x8.splat(0.0);
    let i    : i32   = 0;

    while (i + 8 <= n) {
        let va : f32x8 = f32x8.load(a, i);
        let vb : f32x8 = f32x8.load(b, i);
        acc = f32x8.fma(va, vb, acc);
        i = i + 8;
    }

    let result : f32 = acc.sum();

    // Tail scalaire
    while (i < n) {
        result = result + a[i] * b[i];
        i = i + 1;
    }

    return result;
}
```

### Gain attendu

Sur les kernels critiques (dot product, matmul, convolution,
FFT) : **4 à 7×** par rapport au code scalaire.

### Nouvelles erreurs sema

| Code | Déclencheur | Statut |
|---|---|---|
| E0290 | Type vectoriel utilisé hors contexte numérique | ✓ ajouté |
| E0293 | `f32x8.load` sur un tableau de taille insuffisante | réutilisé (déjà existant) |

---

## Critères de validation (Phase 3)

### Correctness
- [x] HIR `Vec` round-trip + Display.
- [x] Codegen lowers `f32x8` → `<8 x float>`.
- [x] `f32x8.fma(a, b, c)` end-to-end — routes through
      `vector_builtin::lower_fma` (LLVM `llvm.fma.vNfM` intrinsic
      on shapes without runtime kernel ; runtime trampoline
      otherwise).
- [x] `splat` / `load` / `store` / `sum` / `max` / `min` /
      `select` / `shuffle` end-to-end.
- [x] Literal-list constructor `f32x8(1.0, …, 8.0)`.
- [x] Vector arithmetic `a + b`, `a * b`, `a - b`, `a / b`.
- [x] HIR `VectorShape` wrapper + `VectorOp::method_name()` /
      `reduce_op_tag()` centralisation (review pass 2).
- [x] `HirProgram::uses_simd` flag — `emit_simd_init` skipped for
      non-SIMD binaries (review pass 3).
- [x] Cross-platform runtime dispatch (`axle_runtime::simd_dispatch`
      folder, multi-versioned f32x4/f32x8/f64x2/f64x4 kernels).
- [ ] Vector comparison `a > b → mask`. (Phase 3c follow-up.)

### Performance
- [ ] Phase 3 : dot product `f32x8` manuel ≥ 5× plus rapide que
      scalaire O2.

### Vérifications IR

```bash
# Phase 3
axle build prog.axle -O2 --emit=llvm -o prog.ll
grep "llvm.fma.v8f32\|fmuladd" prog.ll
```
