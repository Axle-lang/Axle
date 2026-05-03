# Axle — Spec SIMD & Auto-Vectorisation

> **Objectif** : rendre les boucles Axle aussi rapides que possible automatiquement, avec une syntaxe cohérente avec le reste du langage  
> **Principe** : zéro complexité pour le cas courant, puissance progressive pour les cas avancés  
> **Base de code** : `axle_sema`, `axle_codegen`, `axle_hir`, `axle_common`

---

## Sommaire

1. [Philosophie](#1-philosophie)
2. [Niveau 0 — Auto-vectorisation gratuite](#2-niveau-0--auto-vectorisation-gratuite)
3. [Niveau 1 — @noalias](#3-niveau-1--noalias)
4. [Niveau 2 — @vectorize](#4-niveau-2--vectorize)
5. [Niveau 3 — Types vectoriels explicites](#5-niveau-3--types-vectoriels-explicites)
6. [Architecture compilateur](#6-architecture-compilateur)
7. [Checklist d'implémentation](#7-checklist-dimplémentation)
8. [Critères de validation](#8-critères-de-validation)

---

## 1. Philosophie

### Le problème du SIMD traditionnel

En C++, écrire du SIMD manuel est une punition :

```cpp
// C++ avec intrinsics — illisible, non-portable, fragile
__m256 acc = _mm256_setzero_ps();
for (int i = 0; i < n; i += 8) {
    __m256 a = _mm256_loadu_ps(data_a + i);
    __m256 b = _mm256_loadu_ps(data_b + i);
    acc = _mm256_fmadd_ps(a, b, acc);
}
```

### L'approche Axle

Le développeur écrit du code scalaire lisible. Le compilateur fait le travail :

```axle
// Ce que le développeur écrit
fn dotProduct(a : f32[], b : f32[], n : i32) : f32 {
    let acc : f32 = 0.0;
    for (i of 0..n) {
        acc = acc + a[i] * b[i];
    }
    return acc;
}
// Ce que le compilateur émet → vmulps + vaddps sur 8 floats en parallèle
```

### Règle d'or

> Chaque niveau de contrôle est opt-in. Le niveau 0 est toujours actif. Les niveaux supérieurs sont des annotations ponctuelles sur les sections critiques.

---

## 2. Niveau 0 — Auto-vectorisation gratuite — **DONE**

> Phase 0 landed : `compiler.rs::run_ir_passes` utilise `TargetMachine::get_host_cpu_name()` + `get_host_cpu_features()` quand `opt_level.enables_passes()`. Les Phases 1-3 ci-dessous restent à faire.

### Ce que c'est

LLVM contient deux passes de vectorisation automatique qui s'activent avec `default<O2>` :

- **Loop Vectorizer** : transforme une boucle scalaire en boucle SIMD quand les itérations sont indépendantes
- **SLP Vectorizer** : regroupe des opérations scalaires consécutives indépendantes en une instruction SIMD

### Pourquoi ça ne marche pas encore

`run_ir_passes` dans `compiler.rs` crée la `TargetMachine` avec `"generic"` :

```rust
// compiler.rs — run_ir_passes (état actuel)
let machine = target.create_target_machine(
    &triple,
    "generic",  // ← LLVM ne sait pas qu'il a AVX2 → pas de vectorisation
    "",
    ...
);
```

LLVM voit les opportunités de vectorisation mais ne sait pas quelles instructions émettre. Le fix est une ligne :

```rust
// compiler.rs — run_ir_passes (corrigé)
let (cpu, features) = if self.opt_level.enables_passes() {
    (
        TargetMachine::get_host_cpu_name().to_string(),
        TargetMachine::get_host_cpu_features().to_string(),
    )
} else {
    ("generic".to_string(), String::new())
};
let machine = target.create_target_machine(&triple, &cpu, &features, ...);
```

### Ce que ça active automatiquement

Toutes les boucles dont les itérations sont indépendantes :

```axle
// Toutes ces boucles sont vectorisées automatiquement après le fix

// Scale
for (i of 0..n) { data[i] = data[i] * 2.0; }

// Addition element-wise
for (i of 0..n) { c[i] = a[i] + b[i]; }

// Comparaison + seuil
for (i of 0..n) {
    if (data[i] > threshold) { data[i] = threshold; }
}

// Réduction simple (avec hint de réduction dans le IR)
let sum : f32 = 0.0;
for (i of 0..n) { sum = sum + data[i]; }
```

### Ce que LLVM NE peut pas vectoriser seul

```axle
// Dépendance entre itérations — impossible à vectoriser
for (i of 1..n) {
    data[i] = data[i] + data[i-1];  // i dépend de i-1
}

// Aliasing potentiel entre a[] et b[] — LLVM hésite → Niveau 1
fn copy(a : f32[], b : f32[], n : i32) : void {
    for (i of 0..n) { a[i] = b[i]; }
}

// Appel de fonction dans la boucle — bloque la vectorisation
for (i of 0..n) {
    data[i] = someFunction(data[i]);  // LLVM ne peut pas vectoriser
}
```

### Gain attendu

Sur les boucles denses (sieve, matmul, hash, game of life) : **+20 à +40%** sans aucun changement de code utilisateur.

---

## 3. Niveau 1 — `@noalias` — **DONE**

> Implémenté : `HirParameter.noalias: bool` (`axle_hir/src/program.rs:42`), propagation depuis l'AST dans `function.rs:82`, attribut LLVM `noalias` posé par `param_attrs::apply_noalias_if_pointer` (`axle_codegen/src/hir_codegen/param_attrs.rs:42-53`). L'attribut est silencieusement ignoré sur les params non-pointer pour rester sound.

### Le problème d'aliasing

Quand une fonction reçoit deux tableaux en paramètre, LLVM suppose qu'ils pourraient se chevaucher en mémoire. Cette hypothèse conservatrice empêche la vectorisation même quand c'est sûr.

```axle
// LLVM hésite : est-ce que out et input pointent vers les même zone ?
fn scale(out : f32[], input : f32[], factor : f32, n : i32) : void {
    for (i of 0..n) {
        out[i] = input[i] * factor;  // pas vectorisé par prudence
    }
}
```

### Syntaxe

```axle
// @noalias garantit au compilateur que les tableaux ne se chevauchent pas
fn scale(out : f32[] @noalias, input : f32[] @noalias, factor : f32, n : i32) : void {
    for (i of 0..n) {
        out[i] = input[i] * factor;  // LLVM vectorise librement
    }
}

// Sur les fonctions entières
@noalias
fn matAdd(C : f32[], A : f32[], B : f32[], n : i32) : void {
    for (i of 0..n) { C[i] = A[i] + B[i]; }
}
```

### Sémantique

`@noalias` sur un paramètre tableau est un contrat que le développeur passe au compilateur : "je garantis que ce tableau ne pointe pas vers la même mémoire qu'un autre paramètre". Violation de ce contrat = comportement indéfini (comme `restrict` en C).

Le sema ne peut pas vérifier cet invariant statiquement — c'est la responsabilité du développeur.

### Implémentation

**Sema** — `annotation.rs` : reconnaître `@noalias` sur les paramètres, stocker dans `HirParameter.noalias: bool`.

**Codegen** — `functions.rs` : quand `param.noalias == true`, ajouter l'attribut LLVM `noalias` sur le paramètre :

```rust
// functions.rs — emit_params
if param.noalias {
    fn_val.get_nth_param(i as u32)
        .unwrap()
        .as_any_value_enum()
        .into_pointer_value()
        .as_instruction()
        .map(|instr| instr.add_attribute(
            AttributeLoc::Param(i as u32),
            ctx.context.create_string_attribute("noalias", ""),
        ));
}
```

### Gain attendu

Sur les fonctions qui manipulent plusieurs tableaux (matmul, convolution, copy) : **+5 à +15%** supplémentaire par rapport au niveau 0.

---

## 4. Niveau 2 — `@vectorize`

### Pourquoi

Même avec CPU native et `@noalias`, LLVM peut rester conservatif sur certaines boucles — coût estimé de vectorisation trop élevé, profil de branche trop complexe, etc. `@vectorize` force la décision.

### Syntaxe

```axle
// Forcer la vectorisation avec largeur automatique
@vectorize
for (i of 0..n) {
    data[i] = data[i] * factor + offset;
}

// Forcer avec largeur explicite (8 floats AVX2)
@vectorize(width: 8)
for (i of 0..n) {
    data[i] = data[i] * factor;
}

// Désactiver la vectorisation (pour debug ou cas pathologiques)
@vectorize(disable)
for (i of 0..n) {
    data[i] = slowPath(data[i]);
}

// Unroll seul (sans SIMD)
@unroll(4)
for (i of 0..n) {
    acc = acc + data[i];
}
```

### Sur les fonctions entières

```axle
// Toutes les boucles de cette fonction sont vectorisées si possible
@vectorize
fn processArray(data : f32[], n : i32) : void {
    for (i of 0..n) { data[i] = data[i] * 2.0; }
    for (i of 0..n) { data[i] = data[i] + 1.0; }
}
```

### Ce que le compilateur émet dans l'IR

```llvm
; @vectorize(width: 8) génère ces metadata LLVM sur la boucle
br label %loop, !llvm.loop !42
!42 = !{!42,
        !{!"llvm.loop.vectorize.enable", i1 true},
        !{!"llvm.loop.vectorize.width",  i32 8},
        !{!"llvm.loop.interleave.count", i32 1}}
```

### Implémentation

**HIR** — `axle_hir/src/stmt.rs` : ajouter `vectorize: Option<VectorizeHint>` sur `HirForOfStmt` et `HirWhileStmt`.

```rust
// axle_hir/src/stmt.rs
pub struct VectorizeHint {
    pub enabled: bool,         // true = force, false = disable
    pub width: Option<u32>,    // None = auto, Some(8) = AVX2
    pub unroll: Option<u32>,   // facteur de déroulage
}
```

**Sema** — `stmt/loops.rs` : parser l'annotation et remplir `VectorizeHint`.

**Codegen** — `hir_codegen/loops.rs` : après avoir émis le branch de fin de boucle, attacher les metadata :

```rust
// loops.rs — après build_unconditional_branch vers le header de boucle
if let Some(hint) = &stmt.vectorize {
    let branch_instr = cg.builder.get_insert_block()
        .unwrap()
        .get_last_instruction()
        .unwrap();
    attach_loop_metadata(cg, branch_instr, hint)?;
}

fn attach_loop_metadata(
    cg: &mut ProgramCodegen,
    branch: InstructionValue,
    hint: &VectorizeHint,
) -> Result<(), CodegenError> {
    let ctx = cg.context;
    let mut nodes: Vec<BasicMetadataValueEnum> = vec![];

    if hint.enabled {
        nodes.push(ctx.metadata_node(&[
            ctx.metadata_string("llvm.loop.vectorize.enable").into(),
            ctx.bool_type().const_int(1, false).into(),
        ]).into());
    }
    if let Some(width) = hint.width {
        nodes.push(ctx.metadata_node(&[
            ctx.metadata_string("llvm.loop.vectorize.width").into(),
            ctx.i32_type().const_int(width as u64, false).into(),
        ]).into());
    }

    let loop_id = ctx.metadata_node(&nodes);
    branch.set_metadata(loop_id, cg.module.get_or_insert_named_metadata("llvm.loop"))?;
    Ok(())
}
```

### Gain attendu

Sur les boucles que LLVM refuse de vectoriser sans hint : **+5 à +10%** supplémentaire.

---

## 5. Niveau 3 — Types vectoriels explicites

### Quand l'utiliser

Uniquement pour les kernels vraiment critiques où tu veux contrôler exactement ce qui est émis. 99% du code n'en a pas besoin.

### Types disponibles

```axle
// 128 bits (SSE2 — universel)
i32x4   f32x4   i64x2   f64x2   i16x8   i8x16

// 256 bits (AVX2 — CPUs modernes depuis ~2013)
i32x8   f32x8   i64x4   f64x4   i16x16  i8x32

// 512 bits (AVX-512 — CPUs récents)
i32x16  f32x16  i64x8   f64x8
```

### Opérations

```axle
// Construction
let v : f32x8 = f32x8.splat(0.0);           // tous les lanes à 0
let v : f32x8 = f32x8(1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0);

// Chargement / stockage depuis tableau
let v : f32x8 = f32x8.load(data, i);        // load 8 floats à partir de data[i]
f32x8.store(data, i, v);                     // store 8 floats

// Arithmétique — mêmes opérateurs que les scalaires
let c : f32x8 = a + b;
let c : f32x8 = a * b;
let c : f32x8 = a - b;
let c : f32x8 = a / b;

// FMA — multiply-add en une instruction (crucial pour les performances)
let c : f32x8 = f32x8.fma(a, b, c);         // a * b + c → vfmadd213ps

// Comparaisons → masque
let mask : i32x8 = a > b;                    // 0xFFFFFFFF ou 0x0 par lane
let mask : i32x8 = a == b;

// Select conditionnel
let result : f32x8 = f32x8.select(mask, a, b);  // vblendvps

// Réductions horizontales
let sum : f32 = v.sum();                     // sommer les 8 lanes
let max : f32 = v.max();
let min : f32 = v.min();

// Shuffle
let v2 : f32x8 = v.shuffle([7, 6, 5, 4, 3, 2, 1, 0]);  // reverse
```

### Exemple — dot product AVX2 manuel

```axle
fn dotProduct(a : f32[], b : f32[], n : i32) : f32 {
    let acc  : f32x8 = f32x8.splat(0.0);
    let i    : i32   = 0;

    while (i + 8 <= n) {
        let va : f32x8 = f32x8.load(a, i);
        let vb : f32x8 = f32x8.load(b, i);
        acc = f32x8.fma(va, vb, acc);   // va * vb + acc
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

### Exemple — matrix multiply 32×32 vectorisé

```axle
fn matMul(A : f32[] @noalias, B : f32[] @noalias, C : f32[] @noalias, N : i32) : void {
    for (row of 0..N) {
        for (col of 0..N) {
            let acc : f32x8 = f32x8.splat(0.0);
            let k   : i32   = 0;
            while (k + 8 <= N) {
                let va : f32x8 = f32x8.load(A, row * N + k);
                let vb : f32x8 = f32x8.load(B, col * N + k);
                acc = f32x8.fma(va, vb, acc);
                k = k + 8;
            }
            C[row * N + col] = acc.sum();
        }
    }
}
```

### Implémentation

**HIR** — `axle_hir/src/ty.rs` :

```rust
// ty.rs — ajouter les types vectoriels
pub enum HirType {
    // ... types existants ...
    Vec { elem: Box<HirType>, lanes: u32 },   // f32x8 = Vec { elem: F32, lanes: 8 }
}
```

**Sema** — `types.rs` : parser `f32x8` comme `HirType::Vec { elem: F32, lanes: 8 }`. Parser les builtins `splat`, `load`, `store`, `fma`, `sum`, `max`, `min`, `select`, `shuffle`.

**Codegen** — `types.rs` : mapper vers LLVM vector types :

```rust
// hir_codegen/types.rs
HirType::Vec { elem, lanes } => {
    let elem_ll = self.map(elem)?;
    Ok(match elem_ll {
        BasicTypeEnum::FloatType(ft) => ft.vec_type(*lanes).into(),
        BasicTypeEnum::IntType(it)   => it.vec_type(*lanes).into(),
        _ => return Err(internal_err("vec of non-scalar type")),
    })
}
```

Mapper les builtins vers les intrinsics LLVM :

```rust
// hir_codegen/builtins.rs
BuiltinId::F32x8Fma => {
    // llvm.fma.v8f32 intrinsic
    let fma = cg.module.get_intrinsic("llvm.fma", &[f32x8_ty])?;
    cg.builder.build_call(fma, &[a.into(), b.into(), c.into()], "fma")
}
BuiltinId::F32x8Load => {
    // getelementptr + load <8 x float>
    let gep = cg.builder.build_gep(f32_ty, ptr, &[idx], "vec.gep")?;
    cg.builder.build_load(f32x8_ty, gep, "vec.load")
}
```

### Gain attendu

Sur les kernels critiques (dot product, matmul, convolution, FFT) : **4 à 7×** par rapport au code scalaire.

---

## 6. Architecture compilateur

### Vue d'ensemble des changements

```
axle_common/src/abi.rs
  └── VectorizeHint (struct partagée sema/codegen)

axle_hir/src/ty.rs
  └── HirType::Vec { elem, lanes }

axle_hir/src/stmt.rs
  └── HirForOfStmt.vectorize: Option<VectorizeHint>
  └── HirWhileStmt.vectorize: Option<VectorizeHint>

axle_hir/src/expr.rs
  └── builtins : F32x8Splat, F32x8Load, F32x8Store, F32x8Fma,
                 F32x8Sum, F32x8Max, F32x8Select, F32x8Shuffle, ...

axle_sema/src/hir_builder/
  └── types.rs          — parser f32x8, i32x4 etc.
  └── expr/builtins.rs  — splat, load, store, fma, sum...
  └── stmt/loops.rs     — lire @vectorize et remplir VectorizeHint
  └── function.rs       — lire @noalias sur les params

axle_codegen/src/hir_codegen/
  └── types.rs          — mapper Vec → LLVM vector type
  └── loops.rs          — attacher llvm.loop metadata
  └── builtins.rs       — mapper builtins → intrinsics LLVM
  └── functions.rs      — émettre attribut noalias sur params

axle_codegen/src/compiler.rs
  └── run_ir_passes     — CPU native (fix P4 de l'audit codegen)
```

### Nouvelles erreurs sema

| Code | Déclencheur |
|---|---|
| E0290 | Type vectoriel utilisé hors contexte numérique (`string` dans `f32x8`) |
| E0291 | `@vectorize` sur une boucle non-for (while avec dépendances complexes) |
| E0292 | Largeur de vecteur non supportée par la target (ex: AVX-512 sur CPU sans AVX-512) |
| E0293 | `f32x8.load` sur un tableau de taille insuffisante (statiquement vérifiable) |

### Détection de la target au sema

Le sema doit connaître les capacités SIMD de la target pour rejeter `@vectorize(width: 16)` sur un CPU sans AVX-512 :

```rust
// axle_common/src/target_features.rs (nouveau)
pub struct SimdCapabilities {
    pub max_f32_lanes: u32,   // 4 (SSE), 8 (AVX2), 16 (AVX-512)
    pub max_i32_lanes: u32,
    pub has_fma: bool,
}

impl SimdCapabilities {
    pub fn from_host() -> Self {
        // Interroger LLVM TargetMachine::get_host_cpu_features()
        // et parser les feature strings (+avx2, +avx512f, +fma, ...)
    }
}
```

---

## 7. Checklist d'implémentation

### Phase 0 — Gratuit — **DONE**

- [x] `compiler.rs` — CPU native dans `run_ir_passes` quand `opt_level.enables_passes()` (compiler.rs:173-174)
- [ ] **Valider** : compiler un dot product scalaire avec `-O2 --emit=llvm` et vérifier la présence de `vmulps` dans l'IR (à faire au prochain bench)

### Phase 1 — `@noalias` — **DONE**

- [x] `axle_ast` — `@noalias` reconnu sur les paramètres
- [x] `axle_hir/src/program.rs:42` — `HirParameter.noalias: bool`
- [x] `axle_sema/src/hir_builder/function.rs:82` — propagation depuis l'AST
- [x] `axle_codegen/src/hir_codegen/param_attrs.rs:32-53` — émission de l'attribut LLVM `noalias`

### Phase 2 — `@vectorize` (~1 jour)

- [ ] `axle_common/src/abi.rs` — struct `VectorizeHint { enabled, width, unroll }`
- [ ] `axle_hir/src/stmt.rs` — champ `vectorize: Option<VectorizeHint>` sur `HirForOfStmt`
- [ ] `axle_sema/src/hir_builder/stmt/loops.rs` — parser l'annotation et remplir le champ
- [ ] `axle_sema/src/error.rs` — codes E0291, E0292
- [ ] `axle_codegen/src/hir_codegen/loops.rs` — `attach_loop_metadata`
- [ ] **Test** : `@vectorize(width: 8)` sur une boucle `f32` → metadata `llvm.loop.vectorize.width = 8` dans l'IR

### Phase 3 — Types vectoriels (`f32x8` etc.) (~1 semaine)

- [ ] `axle_hir/src/ty.rs` — `HirType::Vec { elem: Box<HirType>, lanes: u32 }`
- [ ] `axle_sema/src/hir_builder/types.rs` — parser `f32x8`, `i32x4`, etc.
- [ ] `axle_sema/src/hir_builder/expr/builtins.rs` — `splat`, `load`, `store`, `fma`, `sum`, `max`, `min`, `select`, `shuffle`
- [ ] `axle_sema/src/error.rs` — codes E0290, E0293
- [ ] `axle_codegen/src/hir_codegen/types.rs` — mapper `Vec` → LLVM `VectorType`
- [ ] `axle_codegen/src/hir_codegen/builtins.rs` — mapper chaque builtin vers l'intrinsic LLVM
- [ ] **Test** : dot product `f32x8` manuel → même résultat que scalaire, IR contient `fma`

### Phase 4 — Détection target (~3h)

- [ ] `axle_common/src/target_features.rs` — `SimdCapabilities::from_host()`
- [ ] Brancher dans le sema pour rejeter `@vectorize(width: 16)` si pas d'AVX-512

---

## 8. Critères de validation

### Correctness

- [ ] `@vectorize` et `f32x8` produisent les mêmes résultats numériques que le code scalaire équivalent
- [ ] `@noalias` sur des tableaux qui s'alias réellement → UB documenté, pas de crash silencieux du compilateur
- [ ] Les golden values du bench de régression sont inchangées après activation de la vectorisation

### Performance

- [ ] Phase 0 seule : boucle `scale` f32 sur 1M éléments ≥ 4× plus rapide qu'à O0
- [ ] Phase 1 : `fn copy(a @noalias, b @noalias)` → IR contient `vmovups` (pas de scalar loop)
- [ ] Phase 3 : dot product `f32x8` manuel ≥ 5× plus rapide que scalaire O2 sur la même machine

### IR attendu par cas

```bash
# Vérifier la vectorisation automatique (Phase 0)
axle build prog.axle -O2 --emit=llvm -o prog.ll
grep "vmulps\|vaddps\|vmovups\|vpand" prog.ll   # doit trouver des occurrences

# Vérifier @noalias (Phase 1)
grep "noalias" prog.ll

# Vérifier @vectorize metadata (Phase 2)
grep "llvm.loop.vectorize" prog.ll

# Vérifier f32x8 FMA (Phase 3)
grep "llvm.fma.v8f32\|fmuladd" prog.ll
```

---

## Référence rapide — ce que le développeur retient

```axle
// Rien à faire — le compilateur vectorise les boucles simples à O2
for (i of 0..n) { data[i] = data[i] * 2.0; }

// Tableaux non-aliasés → hint au compilateur
fn process(a : f32[] @noalias, b : f32[] @noalias, n : i32) : void { ... }

// Forcer la vectorisation sur une boucle que le compilateur hésite à vectoriser
@vectorize(width: 8)
for (i of 0..n) { data[i] = data[i] * factor + offset; }

// Contrôle total pour les kernels critiques
let acc : f32x8 = f32x8.splat(0.0);
let v   : f32x8 = f32x8.load(data, i);
acc = f32x8.fma(v, coeff, acc);
let result : f32 = acc.sum();
```
