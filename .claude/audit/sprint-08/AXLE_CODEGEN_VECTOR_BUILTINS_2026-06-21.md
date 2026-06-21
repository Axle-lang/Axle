# Audit — `axle_codegen::hir_codegen::vector_builtins` (lowering SIMD)

**Thématique** : lowering des builtins vectoriels HIR → LLVM IR (splat, fma,
réductions horizontales, load/store typés `<NxT>`, select/shuffle, eq,
movemask, extract/insert), routage CPU-dispatch vers les trampolines runtime,
cohérence des shapes de voies (lanes).

**Périmètre lu intégralement** :
`vector_builtins/{mod,splat,fma,reduce,memory,blend,cmp,mask,extract,insert}.rs`.
Lu en transverse pour la cohérence ABI/shape : `axle_hir/src/expr/vector_op.rs`
(`VectorElem`/`VectorShape`/`VectorOp`), `axle_common/src/abi/symbol.rs`
(`simd_fma_symbol`/`simd_reduce_symbol`), `axle_runtime/src/simd_dispatch/{mod,
cpu_features,fma,reduce}.rs` (la cible des trampolines), `mem/index/gep.rs`
(`compute_index_gep`), `labels.rs` (factories `LL_VEC_*`).

**Sévérité dominante** : S3 (dette/convention) + S4 (lisibilité IR).
**Risque de régression des corrections proposées** : très faible — toutes
iso-sémantiques (renommage de labels SSA cosmétiques, centralisation d'une
liste de shapes, ajout de tests). Aucune ne touche la sémantique émise.

**Verdict global de sûreté mémoire** : le périmètre est SAIN. Le dispatch
runtime (cpuid → `AtomicPtr`) est correctement synchronisé (paire
Acquire/Release + repli baseline quand le slot est nul), la cohérence de voies
(`integer_mask`, `vec_llvm_ty`, gardes de largeur sur select/shuffle) est
gardée. Aucun double-free / use-after-free / mismatch de voies trouvé. Les
findings sont de la dette et de la lisibilité, pas des bugs.

---

## Findings

### 1. La réduction entière `Sum` émet l'intrinsic correct mais sous le label LLVM `vec.reduce.fadd`

**Le fait.** Dans le chemin entier de `lower_sum`
(`vector_builtins/reduce.rs:62-77`) :

```rust
} else {
    let intrinsic_name = labels::ll_reduce_iadd_intrinsic(shape.lanes, scalar_tag);
    let fn_ty = elem_ll.fn_type(&[vec_ty.into()], false);
    let func = cg.mcg.module.get_function(&intrinsic_name)
        .unwrap_or_else(|| cg.mcg.module.add_function(&intrinsic_name, fn_ty, None));
    let args: [BasicMetadataValueEnum<'ctx>; 1] = [v.into()];
    let site = cg.mcg.builder
        .build_call(func, &args, labels::LL_VEC_REDUCE_FADD)?;   // ← label "vec.reduce.fadd"
    ...
}
```

L'intrinsic appelé est bien `llvm.vector.reduce.add.*` (via
`ll_reduce_iadd_intrinsic`), mais le **nom SSA du résultat** est
`labels::LL_VEC_REDUCE_FADD` (= `"vec.reduce.fadd"`). Un `i64x2.sum()` produit
donc `%vec.reduce.fadd = call i64 @llvm.vector.reduce.add.v2i64(...)`.

**Pourquoi c'est un risque.** Pas de bug d'exécution (LLVM ignore le nom), mais
l'IR émise est trompeuse : un `--emit=llvm` sur une réduction entière affiche
`fadd` au-dessus d'un `reduce.add`. Pour un débogueur du backend (et pour
l'esprit de CONV-006 : un label = une intention), c'est une fausse piste.

**Correction proposée (iso-sémantique).** Ajouter une constante de label
dédiée `LL_VEC_REDUCE_IADD = "vec.reduce.iadd"` dans `labels.rs` et l'utiliser
dans la branche entière. Aucune sortie machine ne change. **Sévérité : S4.**

---

### 2. `emit_runtime_fma` réutilise un seul label pour ses 4 allocas + 3 stores + call + load

**Le fait.** `vector_builtins/fma.rs:107-133` :

```rust
let a_ptr = cg.build_entry_alloca(vec_ty.into(), labels::LL_VEC_FMA)?;
let b_ptr = cg.build_entry_alloca(vec_ty.into(), labels::LL_VEC_FMA)?;
let c_ptr = cg.build_entry_alloca(vec_ty.into(), labels::LL_VEC_FMA)?;
let out_ptr = cg.build_entry_alloca(vec_ty.into(), labels::LL_VEC_FMA)?;
...
builder.build_store(a_ptr, inputs.a)?;   // implicit, mais les 4 allocas + le load
...                                       // partagent tous "vec.fma"
let loaded = cg.mcg.builder.build_load(vec_ty, out_ptr, labels::LL_VEC_FMA)?;
```

Les quatre `alloca` et le `load` final portent tous le même nom de base
`"vec.fma"`. Idem dans `emit_runtime_reduce` (`reduce.rs:186-202`) où `in_ptr`,
`out_ptr`, le `call` et le `load` partagent tous `LL_VEC_REDUCE_FADD` — et
`out_ptr` est en réalité un slot SCALAIRE, pas un vecteur de réduction `fadd`.

**Pourquoi c'est un risque.** LLVM désambiguïse en suffixant (`%vec.fma`,
`%vec.fma1`, `%vec.fma2`…), donc aucune corruption ; mais l'IR devient illisible
au moment précis (un kernel FMA chaud) où on a le plus besoin de la lire. Le
slot scalaire `out_ptr` de la réduction étiqueté `vec.reduce.fadd` est carrément
mensonger sur sa nature.

**Correction proposée (iso-sémantique).** Introduire des labels distincts —
`LL_VEC_FMA_A/_B/_C/_OUT` (ou un `ll_vec_fma_slot(role)` factory) et un
`LL_VEC_REDUCE_IN` / `LL_VEC_REDUCE_OUT` pour la réduction — et nommer chaque
alloca/store/load par son rôle. Pur renommage de noms SSA ; sortie machine
identique. **Sévérité : S4.**

---

### 3. La liste des shapes à kernel runtime (`has_runtime_kernel`) est un SSOT triplé à la main

**Le fait.** `vector_builtins/mod.rs:102-107` code en dur les quatre shapes
dispatchées :

```rust
pub(super) fn has_runtime_kernel(shape: VectorShape) -> bool {
    matches!(
        (shape.elem, shape.lanes),
        (VectorElem::F32, 4) | (VectorElem::F32, 8) | (VectorElem::F64, 2) | (VectorElem::F64, 4)
    )
}
```

Cette même liste « f32x4 / f32x8 / f64x2 / f64x4 » est répétée, indépendamment :
- côté runtime FMA — les quatre `define_fma_shape!` (`simd_dispatch/fma.rs:149-187`),
- côté runtime réductions — les quatre `define_reduce_shape!` (`simd_dispatch/reduce.rs:114-148`),
- en prose dans les commentaires de `abi/symbol.rs:246-247`.

**Pourquoi c'est un risque.** C'est un canal de dérive entre deux crates (L3
codegen ↔ L3 runtime). Deux scénarios divergents :
- Une shape **dans** `has_runtime_kernel` mais **non enregistrée** côté runtime
  → `declare_runtime_fn(&simd_fma_symbol(...))` émet un `call` vers un symbole
  inexistant → **échec de link** (`lld-link: undefined symbol`), pas de
  diagnostic Axle.
- Une shape **enregistrée** côté runtime mais **absente** de
  `has_runtime_kernel` → codegen retombe silencieusement sur l'intrinsic LLVM
  inline (pas de bug de correction, mais le kernel CPU-dispatché payé côté
  runtime n'est jamais appelé — perte de perf invisible).

Aujourd'hui les trois copies sont alignées (sain), mais rien ne le verrouille.

**Correction proposée (iso-sémantique).** Exposer la liste canonique une seule
fois — p.ex. une `pub const SIMD_DISPATCH_SHAPES: &[(VectorElem, u32)]` dans
`axle_common` (la couche partagée par codegen et runtime), consommée par
`has_runtime_kernel` ET par un `debug_assert!`/test côté runtime qui vérifie que
chaque shape de la liste a bien un slot enregistré. Aucun changement de
comportement tant que les listes sont déjà alignées ; on transforme une dérive
silencieuse future en erreur mécanique. **Sévérité : S3.**

---

### 4. `lower_select` et `lower_movemask` n'ont aucun garde codegen sur le type entier du masque (dépendance totale à sema)

**Le fait.** `blend.rs:30-40` lowate le masque puis fait directement un
`build_int_compare(NE, mask_vec, zero, …)`. `mask.rs:36-41` fait
`build_int_compare(SLT, v, zero, …)`. Si une voie flottante atteignait ce point
(masque `f32xN`), `into_vector_value()` réussirait mais `build_int_compare` sur
un vecteur flottant renvoie une `Err` du builder inkwell — propagée proprement
en `CodegenError`, donc **pas de panic**. Pour `movemask` il y a bien un garde
explicite `shape.elem.is_float() → Err(...)` (`mask.rs:33-35`), mais ce garde
porte sur `shape.elem` (le type de l'opérande source `v`), pas sur le type LLVM
réellement matérialisé.

**Pourquoi c'est un risque.** Faible. La cohérence est garantie par sema (E0716)
et la défaillance éventuelle est une `Err` typée, jamais un crash. C'est
mentionné ici pour calibrer : le contrat « sema décide » est respecté (CONV-001),
et l'absence de re-dérivation côté codegen est correcte. Ce n'est PAS un finding
à « corriger » — toute garde supplémentaire serait une duplication de la
décision sema.

**Correction proposée.** Aucune. Comportement SAIN, documenté ici pour éviter un
durcissement destructeur. **Sévérité : S4 (informationnel).**

---

### 5. Lacune de tests unitaires codegen : seul `cmp.rs` porte un module de tests inline

**Le fait.** Sur les 10 fichiers du périmètre, seul `cmp.rs` embarque un
`#[cfg(test)] mod tests` (compile + `module.verify()` pour `eq` en voies
float et entières). Les lowerings `select` / `shuffle` / `movemask` /
`splat` / `fma` / `reduce` / `load`/`store` / `extract` / `insert` n'ont pas
de test codegen dédié.

La couverture end-to-end existe via `tests/samples/compile_pass/simd/`
(`splat_fma_sum`, `load_store_reduce`, `lane_extract`, `withlane_roundtrip`,
`dot_product`, `unsigned_lanes`) — donc splat/fma/sum/load/store/extract/insert
sont exercés au niveau intégration. En revanche **`select`, `shuffle` et
`movemask` n'apparaissent ni dans un sample ni dans un test unitaire** du
périmètre.

**Pourquoi c'est un risque.** Le pattern le plus subtil du périmètre — la garde
de largeur de voie de `lower_select`/`lower_shuffle` (`out.get_type() != want →
Err`) et le triplet `icmp slt / bitcast <Nxi1>→iN / zext` de `movemask` (avec
l'hypothèse d'endianness « lane 0 = bit 0 ») — n'est verrouillé par aucun test.
Une régression sur le `bitcast` du movemask (p.ex. inversion de l'ordre des
voies) passerait inaperçue jusqu'à ce qu'un utilisateur de SwissTable la trouve.

**Correction proposée (iso-sémantique : ajout de tests, pas de code prod).**
Sur le modèle exact du `compile_eq` de `cmp.rs` (build d'une `HirFunction`
retournant l'op, `compile_hir_to_module(...).verify().unwrap()`) :
- un test `test_lower_movemask_i8x16_packs_msbs_verifies` (vérifie l'IR + le
  contrat « -1 par voie → bit posé »),
- un test `test_lower_select_mask_blend_verifies` (voie float + masque
  `integer_mask`),
- un test `test_lower_shuffle_const_mask_verifies`.
Et un sample `compile_pass/simd/select_shuffle_movemask.axle` couvrant le
triplet au runtime. Aucune ligne de prod modifiée. **Sévérité : S3.**

---

### 6. Le commentaire de `mod.rs` sur `_result_ty` / `_expr_id` documente bien le pass-through — RAS, calibrage positif

**Le fait.** `mod.rs:66-78` : `lower` reçoit `_result_ty` et `_expr_id`
préfixés `_` avec un doc-comment expliquant que chaque lowering re-dérive son
type résultat depuis `shape + op`. C'est exactement le bon choix : pas d'état
illégal représentable, pas de re-dérivation de fait depuis le shape HIR (le
`shape` est lui-même le fait stampé par sema, lu tel quel).

Le dispatcher `match op { … }` (`mod.rs:79-95`) est **exhaustif** sur les 14
variants de `VectorOp`, sans bras `_` — conforme à CONV-003 : ajouter un variant
casse la compilation. SAIN.

**Correction proposée.** Aucune. Documenté pour calibrage. **Sévérité : néant.**

---

### 7. Sûreté du dispatch runtime (cpuid → AtomicPtr) — analysé, SAIN

**Le fait.** Le point de vigilance explicite de la mission (« dispatch non
thread-safe ») a été audité dans `simd_dispatch/{fma,reduce}.rs` :

- Chaque slot est un `static AtomicPtr<()>` initialisé `null`.
- L'installation (`install`) écrit le pointeur en `Ordering::Release`
  (`fma.rs:196`, `reduce.rs:204`).
- Chaque trampoline charge en `Ordering::Acquire` et **retombe sur la baseline
  si le slot est nul** (`fma.rs:138-144`, `reduce.rs:103-109`).

Conséquences :
- **Avant `__axle_simd_init`** (ou si un thread appelle un builtin avant que
  `main` n'ait fini son prologue) : le slot est nul → exécution de la baseline
  portable. Pas d'UB, pas de saut sur pointeur nul.
- **Concurrence init/appel** : la paire Acquire/Release garantit qu'un thread
  qui observe le pointeur installé observe aussi le kernel pleinement écrit. Le
  pool de variants est fonctionnellement équivalent (même résultat voie-à-voie),
  donc une réinstallation idempotente (`init` rappelé) ne casse rien.
- Le `transmute::<*mut (), FmaFn>` est encadré : le pointeur provient toujours
  d'un `f as *mut ()` sur une fn du bon type (`FmaFn`/`ReduceFn`), jamais d'une
  source externe.

**Pourquoi c'est sain.** Aucun double-init destructeur, aucun saut indirect non
gardé, aucune data race au sens du modèle mémoire Rust. Le seul coût est un
`Acquire` load par appel (un simple `mov` sur x86).

**Correction proposée.** Aucune. (Hors périmètre strict — crate `axle_runtime` —
mais c'est la cible directe des `call` émis par le périmètre, donc audité pour
boucler le contrat ABI codegen↔runtime.) **Sévérité : néant.**

---

### 8. Cohérence de voies (lanes) entre opérandes et résultat — analysé, SAINE

**Le fait.** Recherche active d'un mismatch de voies, point de vigilance n°2 de
la mission :

- `eq` (`cmp.rs:40`) émet le `sext` vers `vec_llvm_ty(shape.integer_mask())` —
  une voie float `f32xN` atterrit en `i32xN` (sext dans un vecteur float serait
  une IR illégale ; le test `test_lower_eq_float_lanes_verifies_as_integer_mask`
  le verrouille).
- `select` (`blend.rs:45-48`) et `shuffle` (`blend.rs:79-81`) comparent le type
  LLVM produit à `vec_llvm_ty(shape)` et renvoient `Err` si la largeur dérive —
  LLVM dérive la largeur du `shuffle`/`select` du masque, donc un masque dont le
  nombre de voies diverge de `shape` serait attrapé.
- `load`/`store` (`memory.rs`) chargent/stockent un `<NxT>` typé à partir d'un
  GEP sur l'élément scalaire (`compute_index_gep` renvoie un `ptr` à `elem`),
  donc N voies contiguës depuis `&buf[i]` — sémantique correcte ; `align 1`
  justifié (l'index utilisateur est arbitraire).
- `integer_mask` (`vector_op.rs:109-120`) appaire correctement les largeurs
  (f32↔i32, f64↔i64, i8/u8↔i8…) — couvert par
  `integer_mask_shape_pairs_widths`.

**Correction proposée.** Aucune. SAIN, aucun mismatch trouvé. **Sévérité : néant.**

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Risque correction |
|---|---------|---------------|----------|-------------------|
| 3 | Liste des shapes dispatchées (`has_runtime_kernel`) triplée à la main entre codegen et runtime — dérive future = link error ou perte de dispatch silencieuse | `vector_builtins/mod.rs:102-107` (+ `simd_dispatch/fma.rs:149`, `reduce.rs:114`) | S3 | très faible |
| 5 | Lacune de tests : `select` / `shuffle` / `movemask` sans test unitaire ni sample dédié | `blend.rs`, `mask.rs` | S3 | nul (ajout de tests) |
| 1 | Réduction entière `Sum` nommée sous le label `vec.reduce.fadd` (IR trompeuse) | `vector_builtins/reduce.rs:74` | S4 | très faible |
| 2 | Labels SSA partagés sur tous les allocas/stores/load des trampolines FMA + reduce (IR illisible ; slot scalaire étiqueté `fadd`) | `fma.rs:107-133`, `reduce.rs:186-202` | S4 | très faible |
| 4 | `select`/`movemask` sans garde codegen du type entier du masque | `blend.rs:30-40`, `mask.rs:33-41` | S4 (info) | n/a (ne rien faire) |
| 6 | Dispatcher exhaustif + pass-through `_result_ty`/`_expr_id` documenté | `mod.rs:66-95` | SAIN | — |
| 7 | Dispatch runtime cpuid→AtomicPtr thread-safe (Acquire/Release + repli baseline) | `simd_dispatch/{fma,reduce}.rs` | SAIN | — |
| 8 | Cohérence de voies opérandes↔résultat gardée partout | `cmp.rs`, `blend.rs`, `vector_op.rs` | SAIN | — |

**Conclusion.** Périmètre mûr et défensif. Aucun bug de sûreté mémoire, aucun
mismatch de voies, aucun dispatch non thread-safe. Les seuls leviers de
consolidation sont (a) verrouiller le SSOT de la liste des shapes dispatchées
(#3, le plus utile pour prévenir une dérive codegen↔runtime), (b) combler le
trou de tests sur select/shuffle/movemask (#5), et (c) deux nettoyages de labels
SSA purement cosmétiques (#1, #2). Tout est iso-sémantique.
