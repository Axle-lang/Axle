# Axle — SIMD : surface finale & récupération des valeurs

> Référence autonome du sous‑système vectoriel d'Axle. Couvre les types, les 14 opérations (12 actuelles + 2 ajoutées), la **récupération des valeurs scalaires** depuis un vecteur, et le plan d'implémentation. Source de vérité pour la surface utilisateur SIMD 1.0.
>
> **Statut** : le sous‑système est **livré** (types + ops + dispatch CPU + kernels runtime + auto‑vectorisation). Ce document fige la *surface canonique* (méthodes d'instance) et **ajoute** l'extraction/insertion de lane qui manquait.

---

## 1. Le modèle mental en une image

Un type SIMD est un **registre matériel** contenant `lanes` scalaires côte à côte, traités en une seule instruction.

```
f64x4  =  ┌────────┬────────┬────────┬────────┐
          │ lane 0 │ lane 1 │ lane 2 │ lane 3 │     (4 × f64 = 256 bits)
          └────────┴────────┴────────┴────────┘
```

Trois étapes typiques :
1. **Produire** un vecteur (depuis un scalaire, un tableau, ou une liste).
2. **Opérer** dessus (arithmétique, fma, comparaison…) — tout se fait sur les 4 lanes à la fois.
3. **Récupérer** des scalaires (la partie qui posait problème — voir §4).

---

## 2. Types vectoriels

### 2.1 Nomenclature

Un type s'écrit `<scalaire>x<lanes>` : `f64x4`, `i32x8`, `i8x16`…

```
elem ∈ { i8, i16, i32, i64, f32, f64 }
```

### 2.2 Formes légales (gate largeur totale ∈ {64, 128, 256, 512} bits)

| Total | f32 | f64 | i8 | i16 | i32 | i64 |
|---|---|---|---|---|---|---|
| **64 bits** | `f32x2` | — | `i8x8` | `i16x4` | `i32x2` | — |
| **128 bits** | `f32x4` | `f64x2` | `i8x16` | `i16x8` | `i32x4` | `i64x2` |
| **256 bits** | `f32x8` | `f64x4` | `i8x32` | `i16x16` | `i32x8` | `i64x4` |
| **512 bits** | `f32x16` | `f64x8` | `i8x64` | `i16x32` | `i32x16` | `i64x8` |

Hors de ce gate (`f32x3`, `i64x5`, `f32x32`…) ⇒ le nom ne résout pas comme type SIMD et tombe sur `E0014 Undefined type`. La contrainte épouse les largeurs de registres naturelles de LLVM ; un hôte sans AVX voit LLVM *légaliser* (ex. découper un `<8 x f32>` en deux `<4 x f32>`).

---

## 3. Les 14 opérations — surface finale

> **Règle de receveur (la correction de lisibilité clé).** Les opérations se divisent en deux familles :
> - **Producteurs** (fabriquent un vecteur, n'ont pas de vecteur receveur) → **receveur = le nom du type** : `f64x4.splat(…)`.
> - **Opérations** (transforment/lisent un vecteur existant) → **receveur = la valeur vecteur** : `v.sum()`, `a.fma(b,c)`.
>
> La forme actuelle du code passe *tout* en statique (`f64x4.sum(v)`), ce qui se lit « méthode statique » alors qu'on opère sur une valeur — c'est la source du « pas intelligible ». La forme d'instance est la cible 1.0 (les doc‑comments `vector_op.rs` la désignent déjà comme « surface future »).

### 3.1 Producteurs (receveur = type)

```axle
let z : f64x4 = f64x4.splat(0.0);            // broadcast d'un scalaire sur toutes les lanes
let v : f64x4 = f64x4(1.0, 2.0, 3.0, 4.0);   // littéral : exactement `lanes` arguments
let w : f64x4 = f64x4.load(buf, i);          // charge <4 x f64> depuis &buf[i] (align=1)
```

### 3.2 Opérations (receveur = valeur)

```axle
// — Arithmétique élémentaire (mêmes (elem, lanes) des deux côtés ; pas de broadcast) —
let s : f64x4 = a + b;        // + - * / %  lowering via le chemin scalaire (inkwell accepte les opérandes vecteur)

// — Fused multiply-add (lanes flottantes uniquement ; E0718 sur lanes entières) —
let r : f64x4 = a.fma(b, c);  // a*b + c

// — Réductions horizontales → SCALAIRE —
let total : f64 = v.sum();
let hi    : f64 = v.max();
let lo    : f64 = v.min();

// — Mémoire —
v.store(buf, i);              // écrit les `lanes` scalaires en mémoire à &buf[i]

// — Permutation par index const —
let rev : f64x4 = v.shuffle([3, 2, 1, 0]);

// — Blend masqué —
let bl : f64x4 = mask.select(a, b);          // lane = a si mask, sinon b

// — Comparaison → masque (-1 dans les lanes égales, 0 sinon) —
let m : i32x4 = a.eq(b);

// — Pack des MSB de chaque lane dans les bits bas d'un i32 —
let bits : i32 = m.movemask();
```

### 3.3 **AJOUT figé : extraction / insertion de lane** (les 2 opérations manquantes)

C'est ce qui manquait pour « récupérer la lane k sans passer par un tampon » :

```axle
let x2 : f64   = v[2];               // EXTRACTION — index const ∈ [0, lanes)
let x2b : f64  = v.lane(2);          // forme méthode équivalente (au choix)
let v2 : f64x4 = v.withLane(2, 9.0); // INSERTION non destructive → NOUVEAU vecteur
```

- `v[k]` / `v.lane(k)` → `extractelement <lanes x elem> v, i32 k` → résultat typé `elem` (le scalaire de lane).
- `v.withLane(k, x)` → `insertelement` → résultat `Vec<elem, lanes>`.
- **`k` doit être un littéral const** ∈ `[0, lanes)` (vérifié sema). Index dynamique non supporté (lent sur la plupart des cibles ; à rediscuter plus tard).

### 3.4 Tableau récapitulatif

| Famille | Op | Forme finale | Résultat |
|---|---|---|---|
| Producteur | splat | `Tx.splat(scalar)` | `Vec` |
| Producteur | littéral | `Tx(v0, …, v{L-1})` | `Vec` |
| Producteur | load | `Tx.load(buf, i)` | `Vec` |
| Opération | store | `v.store(buf, i)` | `void` |
| Opération | arith `+ - * / %` | `a + b` | `Vec` |
| Opération | fma | `a.fma(b, c)` | `Vec` |
| Réduction | sum / max / min | `v.sum()` / `v.max()` / `v.min()` | **`elem`** |
| Opération | select | `mask.select(a, b)` | `Vec` |
| Opération | shuffle | `v.shuffle([idx…])` | `Vec` |
| Comparaison | eq | `a.eq(b)` | `Vec` masque |
| Masque | movemask | `m.movemask()` | `i32` |
| **Extraction** | **lane** | **`v[k]` / `v.lane(k)`** | **`elem`** |
| **Insertion** | **withLane** | **`v.withLane(k, x)`** | **`Vec`** |

---

## 4. **Récupérer des scalaires depuis un vecteur** (la question centrale)

Un vecteur est opaque : pour en sortir des valeurs dans des variables locales, voici les **quatre** voies, par intention.

### Voie A — Tu veux UNE valeur agrégée → réduction

```axle
let v : f64x4 = f64x4(10.0, 20.0, 30.0, 40.0);
let total : f64 = v.sum();      // 100.0
let hi    : f64 = v.max();      // 40.0
let lo    : f64 = v.min();      // 10.0
```

### Voie B — Tu veux TOUTES les lanes → store + index

```axle
let v : f64x4 = a.fma(b, c);
let buf : f64[4] = f64[4];      // tampon local
v.store(buf, 0);                // écrit les 4 lanes en mémoire
let l0 : f64 = buf[0];          // lane 0 → local
let l1 : f64 = buf[1];
let l2 : f64 = buf[2];
let l3 : f64 = buf[3];
```

> C'est l'« unpack » standard. Quand le tampon ne s'échappe pas, LLVM remplace souvent le store+reload par des `extractelement` directs — donc pas de pénalité mémoire réelle dans le cas courant.

### Voie C — Tu veux UNE lane précise → extraction directe (voie ajoutée §3.3)

```axle
let v : f64x4 = a.fma(b, c);
let third : f64 = v[2];         // directement, sans tampon
```

### Voie D — Tu veux savoir QUELLES lanes matchent → masque + movemask

```axle
let m : i32x4 = a.eq(b);
let bits : i32 = m.movemask();  // ex. 0b1010 = lanes 1 et 3 égales
if (bits != 0) { /* au moins une lane a matché */ }
```

### Quelle voie choisir ?

| Tu veux… | Voie | Coût |
|---|---|---|
| somme / max / min des lanes | **A** (`v.sum()`) | 1 réduction horizontale |
| toutes les lanes en locals | **B** (`store` + index) | 1 store + N loads (souvent élidés) |
| une seule lane connue à la compilation | **C** (`v[k]`) | 1 `extractelement` |
| le motif de match d'une comparaison | **D** (`movemask`) | 1 op de pack |

---

## 5. Exemples complets

### 5.1 Produit scalaire (dot product)

```axle
fn dot4(a : f64[4], b : f64[4]) : f64 {
    let va : f64x4 = f64x4.load(a, 0);
    let vb : f64x4 = f64x4.load(b, 0);
    let prod : f64x4 = va * vb;          // multiplication lane-par-lane
    return prod.sum();                    // réduction → scalaire (Voie A)
}
```

### 5.2 Mise à l'échelle, puis ré-extraction complète

```axle
fn scale_unpack(xs : f64[4], factor : f64) : f64 {
    let v : f64x4 = f64x4.load(xs, 0);
    let scaled : f64x4 = v * f64x4.splat(factor);
    let total : f64 = scaled.sum();       // Voie A : agrégat
    scaled.store(xs, 0);                   // Voie B : réécrit le tableau d'origine
    let first : f64 = scaled[0];           // Voie C : lane directe
    return total + first;
}
```

### 5.3 Filtrage par masque

```axle
fn count_equal(a : i32x4, b : i32x4) : i32 {
    let m : i32x4 = a.eq(b);               // -1 où égal
    let bits : i32 = m.movemask();         // bits bas = motif d'égalité
    // popcount manuel sur 4 bits
    let n : i32 = 0;
    if ((bits & 1) != 0) { n = n + 1; }
    if ((bits & 2) != 0) { n = n + 1; }
    if ((bits & 4) != 0) { n = n + 1; }
    if ((bits & 8) != 0) { n = n + 1; }
    return n;
}
```

---

## 6. Auto‑vectorisation (rappel — complémentaire au SIMD explicite)

Tu n'as pas *toujours* besoin d'écrire du SIMD à la main. Deux chemins automatiques coexistent :

```axle
// (1) Réécriture sema garantie : une boucle affine élément-par-élément même-index
//     est transformée en boucle vectorielle + queue scalaire, indépendamment du
//     cost-model de LLVM.
for i of 0..n {
    c[i] = a[i] + b[i];          // réécrit en interne en f64x?-wide steps
}

// (2) Hint utilisateur : forcer la décision quand on sait que ça vaut le coup.
@vectorize
for i of 0..n { c[i] = a[i] * b[i]; }    // émet !llvm.loop.vectorize.enable

@unroll(4)
for i of 0..n { arr[i] = compute(i); }   // émet !llvm.loop.unroll.count = 4
```

Le SIMD explicite (§3) reste la voie quand tu veux contrôler exactement le shape, les réductions, les masques.

---

## 7. Codes d'erreur SIMD

| Code | Déclenchement |
|---|---|
| `E0714`–`E0718` | dispatch de méthode vectorielle : arité, type d'argument, op inconnue, `fma`/réduction sur lanes entières, etc. |
| `E0716` (famille index) | **`v[k]` / `v.lane(k)` / `v.withLane(k, …)` avec `k` hors `[0, lanes)` ou non‑const** *(à câbler avec l'ajout §3.3)* |
| `E0001` | mismatch de shape sur arithmétique (cross‑shape, non‑numérique), `@vectorize(width:N)` non supporté par l'hôte |
| `E0014` | nom de type `Tx<L>` hors du gate de largeur |

---

## 8. Plan d'implémentation (pour Claude Code)

1. **Dispatch d'instance.** Ajouter un bras *primitive‑method dispatch* : sur un local de type `HirType::Vec`, router `v.method(args)` vers `make_vec_call` (aujourd'hui seul `Tx<L>.method(v, args)` est câblé via `try_vector_method`). Conserver la forme statique pour `splat` / `load` / littéral (producteurs).
2. **Extract / Insert.** Deux nouveaux `VectorOp::{Extract, Insert}`. Sema valide l'index const ∈ `[0, lanes)` (famille `E0714‑E0718`). Codegen → `build_extract_element` / `build_insert_element` (inkwell). Câbler `v[k]` (brancher le parse d'index si le receveur est `Vec`) **et** `v.lane(k)` / `v.withLane(k, x)`.
3. **Doc.** `vector_op.rs` : la forme instance devient la forme documentée ; la statique reste pour les producteurs. Mettre à jour `docs/src/vectorisation/simd.md`.
4. **Samples.** Ajouter en `compile_pass` : `instance_reduce.axle` (`v.sum()`), `lane_extract.axle` (`v[k]`), `withlane_roundtrip.axle`. En `compile_fail` : `lane_index_out_of_range.axle`, `lane_index_dynamic.axle`.
5. **Compat.** Garder transitoirement la forme statique `Tx<L>.sum(v)` en alias le temps du sweep des samples existants, puis la retirer (ou la laisser pour les producteurs seulement).

---

## TL;DR

- **Types** : `<elem>x<lanes>`, largeur totale ∈ {64,128,256,512}.
- **Producteurs** sur le type (`f64x4.splat`, `.load`, littéral), **opérations** sur la valeur (`v.sum()`, `a.fma(b,c)`, `v.store(buf,i)`).
- **Récupérer des scalaires** : `v.sum()` (agrégat), `v.store(buf,0)`+`buf[k]` (toutes lanes), **`v[k]`** (une lane — ajouté), `m.movemask()` (motif de match).
- Le SIMD explicite cohabite avec l'auto‑vectorisation (`@vectorize`, réécriture sema).

*Fin du document SIMD.*
