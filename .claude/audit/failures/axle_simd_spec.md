# Axle — Spec SIMD & Auto-Vectorisation

> **Objectif** : rendre les boucles Axle aussi rapides que
> possible automatiquement, avec une syntaxe cohérente avec le
> reste du langage.
> **Principe** : zéro complexité pour le cas courant, puissance
> progressive pour les cas avancés.

---

## Statut

| Niveau | Statut |
|---|---|
| 0 — Auto-vectorisation gratuite (CPU native dans `run_ir_passes`) | ✅ DONE |
| 1 — `@noalias` sur paramètres pointer | ✅ DONE |
| 2 — `@vectorize`, `@vectorize(disable)`, `@vectorize(width: N)`, `@unroll(N)` sur boucles | ✅ DONE |
| 3 — Types vectoriels explicites (`f32x8`, etc.) | ⏳ À faire (~1s) |
| 4 — Détection target (`SimdCapabilities::from_feature_string`) | ✅ DONE |

Les niveaux DONE sont tracés dans le code (search par
`@vectorize` / `noalias` / `SimdCapabilities` / `host_simd_capabilities`).
Détails historiques + IR examples dans `git log` sur ce fichier
(commit `61fbbb9` carries la spec intégrale).

---

## Niveau 3 — Types vectoriels explicites (open work)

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

### Implémentation requise

**HIR** — `axle_hir/src/ty.rs` :

```rust
pub enum HirType {
    // ... existants ...
    Vec { elem: Box<HirType>, lanes: u32 },
}
```

**Sema** — `types.rs` : parser `f32x8` comme
`HirType::Vec { elem: F32, lanes: 8 }`. Builtins : `splat`,
`load`, `store`, `fma`, `sum`, `max`, `min`, `select`, `shuffle`.

**Codegen** — `types.rs` :

```rust
HirType::Vec { elem, lanes } => {
    let elem_ll = self.map(elem)?;
    Ok(match elem_ll {
        BasicTypeEnum::FloatType(ft) => ft.vec_type(*lanes).into(),
        BasicTypeEnum::IntType(it)   => it.vec_type(*lanes).into(),
        _ => return Err(internal_err("vec of non-scalar type")),
    })
}
```

Builtins → intrinsics LLVM :

```rust
BuiltinId::F32x8Fma => {
    let fma = cg.module.get_intrinsic("llvm.fma", &[f32x8_ty])?;
    cg.builder.build_call(fma, &[a.into(), b.into(), c.into()], "fma")
}
BuiltinId::F32x8Load => {
    let gep = cg.builder.build_gep(f32_ty, ptr, &[idx], "vec.gep")?;
    cg.builder.build_load(f32x8_ty, gep, "vec.load")
}
```

### Gain attendu

Sur les kernels critiques (dot product, matmul, convolution,
FFT) : **4 à 7×** par rapport au code scalaire.

### Nouvelles erreurs sema

| Code | Déclencheur |
|---|---|
| E0290 | Type vectoriel utilisé hors contexte numérique |
| E0293 | `f32x8.load` sur un tableau de taille insuffisante |

---

## Phase 2 — follow-up open

- [ ] Self-référence dans `!llvm.loop` — inkwell 0.6 n'expose
      pas `LLVMMDNodeInContext2` + `replace_all_uses_with`
      directement ; LLVM honore la propriété sans la self-ref
      pour `LoopVectorize`, mais certaines passes dépendent de
      l'identité de loop.

---

## Critères de validation (Phase 3)

### Correctness
- [ ] Phase 3 (`f32x8` etc.) — gated on Phase 3.

### Performance
- [ ] Phase 3 : dot product `f32x8` manuel ≥ 5× plus rapide que
      scalaire O2.

### Vérifications IR

```bash
# Phase 3
axle build prog.axle -O2 --emit=llvm -o prog.ll
grep "llvm.fma.v8f32\|fmuladd" prog.ll
```
