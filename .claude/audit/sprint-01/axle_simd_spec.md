# Axle — Spec SIMD & Auto-Vectorisation

> **Objectif** : rendre les boucles Axle aussi rapides que
> possible automatiquement, avec une syntaxe cohérente avec le
> reste du langage.
> **Principe** : zéro complexité pour le cas courant, puissance
> progressive pour les cas avancés.

---

## Statut

Niveaux 0, 1, 2, 3, 4 livrés (cf. `git log` — `61fbbb9` porte la
spec intégrale ; chercher `@vectorize` / `noalias` /
`SimdCapabilities` / `host_simd_capabilities`).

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

---

## Critères de validation (Phase 3)

### Correctness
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
