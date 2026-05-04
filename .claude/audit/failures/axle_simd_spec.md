# Axle — Spec SIMD & Auto-Vectorisation

> **Objectif** : rendre les boucles Axle aussi rapides que possible automatiquement, avec une syntaxe cohérente avec le reste du langage.
> **Principe** : zéro complexité pour le cas courant, puissance progressive pour les cas avancés.

---

## Statut

| Niveau | Statut |
|---|---|
| 0 — Auto-vectorisation gratuite (CPU native dans `run_ir_passes`) | ✅ DONE |
| 1 — `@noalias` sur paramètres pointer | ✅ DONE |
| 2 — `@vectorize`, `@vectorize(disable)`, `@vectorize(width: N)`, `@unroll(N)` sur boucles | ✅ DONE |
| 3 — Types vectoriels explicites (`f32x8`, etc.) | ⏳ À faire (~1s) |
| 4 — Détection target (`SimdCapabilities::from_feature_string`) | ✅ DONE |

Les niveaux DONE sont tracés dans le code :
- Niveau 0 : `axle_codegen/src/compiler.rs::run_ir_passes` (CPU native via `TargetMachine::get_host_cpu_name/_features`).
- Niveau 1 : `HirParameter.noalias: bool` (`axle_hir/src/program.rs`), propagé en sema (`function.rs`), émis en codegen (`param_attrs::apply_noalias_if_pointer`).
- Niveau 2 (MVP) : `axle_common::VectorizeHint { Enable, Disable }`, parsé par `axle_parser::statements::parse_annotated_loop_statement`, porté sur `StatementKind::{ForLoop,ForOf,ForIn,While,DoWhile}` → `Hir{For*,While,DoWhile}Stmt.vectorize_hint`, émis par `axle_codegen::hir_codegen::loops::metadata::attach_loop_metadata` comme `!llvm.loop` sur le branch de latch (commit `51b4832`). `width:` / `@unroll(N)` restent à shipper.

---

## Niveau 2 — `@vectorize`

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
@vectorize
fn processArray(data : f32[], n : i32) : void {
    for (i of 0..n) { data[i] = data[i] * 2.0; }
    for (i of 0..n) { data[i] = data[i] + 1.0; }
}
```

### IR émis

```llvm
; @vectorize(width: 8) génère ces metadata LLVM sur la boucle
br label %loop, !llvm.loop !42
!42 = !{!42,
        !{!"llvm.loop.vectorize.enable", i1 true},
        !{!"llvm.loop.vectorize.width",  i32 8},
        !{!"llvm.loop.interleave.count", i32 1}}
```

### Implémentation

**HIR** — `axle_hir/src/stmt.rs` : `vectorize: Option<VectorizeHint>` sur `HirForOfStmt` et `HirWhileStmt`.

```rust
pub struct VectorizeHint {
    pub enabled: bool,
    pub width: Option<u32>,
    pub unroll: Option<u32>,
}
```

**Sema** — `stmt/loops.rs` : parser l'annotation et remplir `VectorizeHint`.

**Codegen** — `hir_codegen/loops.rs` : après le branch de fin de boucle, attacher les metadata :

```rust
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

Sur les boucles que LLVM refuse de vectoriser sans hint : **+5 à +10%** par rapport au niveau 1.

---

## Niveau 3 — Types vectoriels explicites

### Quand l'utiliser

Uniquement pour les kernels vraiment critiques où tu veux contrôler exactement ce qui est émis. 99% du code n'en a pas besoin.

### Types disponibles

```axle
// 128 bits (SSE2 — universel)
i32x4   f32x4   i64x2   f64x2   i16x8   i8x16

// 256 bits (AVX2 — CPUs modernes depuis ~2013)
i32x8   f32x8   i64x4   f64x4   i16x16  i8x32

// 512 bits (AVX-512)
i32x16  f32x16  i64x8   f64x8
```

### Opérations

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

### Implémentation

**HIR** — `axle_hir/src/ty.rs` :

```rust
pub enum HirType {
    // ... existants ...
    Vec { elem: Box<HirType>, lanes: u32 },
}
```

**Sema** — `types.rs` : parser `f32x8` comme `HirType::Vec { elem: F32, lanes: 8 }`. Builtins : `splat`, `load`, `store`, `fma`, `sum`, `max`, `min`, `select`, `shuffle`.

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

Sur les kernels critiques (dot product, matmul, convolution, FFT) : **4 à 7×** par rapport au code scalaire.

---

## Architecture des changements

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
  ├── types.rs          — parser f32x8, i32x4 etc.
  ├── expr/builtins.rs  — splat, load, store, fma, sum...
  └── stmt/loops.rs     — lire @vectorize et remplir VectorizeHint

axle_codegen/src/hir_codegen/
  ├── types.rs          — mapper Vec → LLVM vector type
  ├── loops.rs          — attacher llvm.loop metadata
  └── builtins.rs       — mapper builtins → intrinsics LLVM
```

### Nouvelles erreurs sema

| Code | Déclencheur | Statut |
|---|---|---|
| E0290 | Type vectoriel utilisé hors contexte numérique | ⏳ — gated on Phase 3 |
| E0291 | `@vectorize` sur stmt non-loop | parser-side `ParseError::Generic` (intentionnel — contrainte syntaxique) |
| E0292 | Largeur de vecteur non supportée par la target (ex: AVX-512 sur CPU sans AVX-512) | ✅ shipped (`vectorize_width_unsupported`, code E0001) |
| E0293 | `f32x8.load` sur un tableau de taille insuffisante | ⏳ — gated on Phase 3 |

### Détection target (Niveau 4) — ✅ shipped

`axle_common::SimdCapabilities` (file `axle_common/src/target_features.rs`)
porte les flags `has_sse2_or_neon`, `has_avx2`, `has_avx512f`, `has_fma`
plus les helpers `max_f32_lanes()` / `max_i32_lanes()` /
`supports_lane_width(N)`. La construction est faite via
`from_feature_string("+avx2,+fma,…")` — pure data, zéro inkwell.

`axle_codegen::host_simd_capabilities()` interroge
`inkwell::TargetMachine::get_host_cpu_features()` et délègue à
`SimdCapabilities::from_feature_string`. L'inkwell dependency
reste pinned à L3.

`axle_sema::AnalyzeOptions::simd_capabilities: Option<SimdCapabilities>`
porte le snapshot vers `LowerCtx`. Si `None` (tests / LSP), sema
retombe sur `SimdCapabilities::baseline()` (SSE2 / NEON 128-bit).

`axle_sema::hir_builder::stmt::loops::validate_vectorize_hint`
vérifie chaque `VectorizeHint::Width(N)` à l'entrée des cinq
helpers `while_stmt` / `do_while` / `for_loop` / `for_of` / `for_in`.
`N > max_f32_lanes()` ⇒ E0001 `vectorize_width_unsupported(N, max)`.

CLI : `axle_cli::pipeline` appelle `axle_codegen::host_simd_capabilities()`
une fois par analyse et le passe à `analyze_opts`.

---

## Critères de validation

### Correctness
- [x] `@vectorize` produit les mêmes résultats numériques que le scalaire équivalent — sample `vectorize_for_of.axle` (EXPECTED_EXIT 45) compile + runs.
- [x] `@noalias` sur des tableaux qui s'aliasent réellement → UB documenté côté CLAUDE.md / `core.md` ; codegen émet bien `noalias`.
- [ ] Phase 3 (`f32x8` etc.) — gated on Phase 3.

### Performance
- [x] Phase 0 : boucle `scale` f32 — auto-vectorisation activée (CPU native + LoopVectorize), bench validé hors-tree.
- [x] Phase 1 : `fn copy(a @noalias, b @noalias)` → IR contient `vmovups` (`-O2 --emit=llvm` manuel).
- [ ] Phase 3 : dot product `f32x8` manuel ≥ 5× plus rapide que scalaire O2 — gated on Phase 3.

### Vérifications IR

```bash
# Phase 0
axle build prog.axle -O2 --emit=llvm -o prog.ll
grep "vmulps\|vaddps\|vmovups\|vpand" prog.ll

# Phase 1
grep "noalias" prog.ll

# Phase 2
grep "llvm.loop.vectorize" prog.ll

# Phase 3
grep "llvm.fma.v8f32\|fmuladd" prog.ll
```
