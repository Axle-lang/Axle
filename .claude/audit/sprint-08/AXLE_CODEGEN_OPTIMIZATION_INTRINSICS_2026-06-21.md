# Audit — axle_codegen / optimization / intrinsics

**Périmètre** : `crates/axle_codegen/src/hir_codegen/optimization/intrinsics/`
(`mod.rs`, `memcpy_inline.rs`, `assume.rs`, `fast_math.rs`, `lifetime.rs`),
plus les sites appelants traversés pour vérifier les contrats d'entrée
(`loops/idiom.rs`, `runtime/call_builder.rs`, `alloc/stack.rs`,
`alloc/arena_inline.rs`, `exit.rs`, `aggregates/array/fill.rs`) et le côté
sema qui stampe (`hir_passes/array_idioms/mod.rs`, `axle_hir::array_fill`).

**Thématique** : intrinsics LLVM (`@llvm.memcpy.inline`, `@llvm.memset`,
`@llvm.assume`, `@llvm.lifetime.start/end`, fast-math flags), paramétrage,
alignement, volatile, longueur constante.

**Sévérité dominante** : S3 (dette de convention + dead code). Aucun bug de
sûreté mémoire trouvé : le paramétrage des intrinsics (alignement, longueur
const, volatile, sentinelle de lifetime) est correct et les gardes
critiques (clamp de count négatif, même-buffer, len ≤ 64) sont en place et
testées au niveau IR.

**Risque de régression des corrections proposées** : très faible. Les
findings actionnables sont : suppression d'un dead code, remplacement d'un
literal `""` par la constante `labels::LL_NOOP` déjà existante (identiques au
bit près), et ajout de tests. Tout est strictement iso-sémantique.

---

## Constat de santé (ce qui est SAIN — à ne pas « corriger »)

Avant les findings, je calibre : ce module est globalement très propre et
les invariants mémoire les plus dangereux sont déjà gardés exactement une
fois. Concrètement vérifié :

1. **`@llvm.memcpy.inline` — longueur constante** : la 3e opérande est
   `cg.context.i64_type().const_int(len, false)` avec `len: u64` provenant de
   `ArrayBulkMode::Inline { bytes }`, stampé par sema
   (`pick_bulk_mode`, `array_idioms/mod.rs:354`). Le contrat « length MUST be a
   compile-time constant » est respecté par construction. ✅
2. **`@llvm.memcpy.inline` — borne de taille** : sema rejette
   `total == 0 || total > MEMCPY_INLINE_MAX_BYTES` (`array_idioms/mod.rs:351`,
   seuil centralisé dans `axle_common::limits::MEMCPY_INLINE_MAX_BYTES = 64`,
   CONV-007 respecté). Codegen n'a donc jamais à re-vérifier. ✅
3. **Alignement de `memcpy.inline`** : `align = scalar_byte_size(storage_ty)`
   (1/2/4/8 — toujours une puissance de 2, requis par l'attribut LLVM `align`).
   Le pointeur passé est `offset_buffer(buffer, lo*elem_size)` ; comme
   `lo*elem_size` est un multiple de `elem_size` et que la base du buffer typé
   est au moins élément-alignée, l'attribut `align(elem_size)` est honnête.
   Le mode `Inline` n'est jamais choisi pour un agrégat (sema
   `storage_byte_size` renvoie `None` → `RuntimeIntrinsic`), donc le cas
   `align=1` n'atteint que `build_memcpy` (conservateur). ✅
4. **`memcpy.inline` — non-overlap** : `is_same_buffer` (comparaison SSA
   `as_value_ref`) court-circuite `arr[i]=arr[i]` AVANT d'émettre l'intrinsic
   (`idiom.rs:96`), évitant l'UB d'un memcpy sur plage chevauchante. ✅
5. **`isvolatile = i1 false`** : `memcpy.inline.rs:57` — non-volatile, correct
   pour une copie de tableau ordinaire. ✅
6. **`@llvm.lifetime` — sentinelle de taille** : `emit_start`/`emit_end`
   utilisent `i64 -1` (`const_int(u64::MAX, true)`), la sentinelle « whole
   allocation » de LLVM, car `size_of()` produit une constexpr `ptrtoint(GEP)`
   que l'opérande `immarg` rejette. Le commentaire l'explique correctement. ✅
7. **`@llvm.lifetime` — ordre end vs reads** : dans `exit.rs`, les
   `lifetime.end` sont émis (l.97-100) APRÈS `flush_pending_defers`,
   `emit_pending_cleanups`, `emit_owned_ffi_string_frees`, `arena_reset` — donc
   aucun read d'alloca après son `lifetime.end`. Pas de use-after-lifetime-end. ✅
8. **`@llvm.assume`** : émis uniquement dans le ok-block dominé par la garde
   (`call_builder.rs:272`), avec `not_bad = xor(bad, 1)`. Le no-op sur la
   constante `1` (`assume.rs:59`) est correct ; le cas où `bad` folde à `1`
   produit `assume(false)` mais le ok-block est alors réellement
   inatteignable (la garde panique toujours), donc sémantiquement correct. ✅
9. **fast-math** : le mapping `FpMode → FMF_*` est exhaustif (`match mode`,
   pas de bras `_`, CONV-003), bien testé (3 tests), et l'application est gardée
   par `can_use_fast_math_flags()` (les constantes ne reçoivent pas de flags). ✅
10. **Idempotence des déclarations d'intrinsics** : chaque `intr_*` fait
    `get_function` avant `add_function` → une seule `declare` par module. ✅
11. **Pas de re-dérivation de shape HIR dans codegen** (CONV-001/002) : la
    décision Inline-vs-RuntimeIntrinsic est stampée par sema sur
    `ArrayBulkMode` ; codegen lit le champ via un `match lower_mode` exhaustif. ✅

---

## Findings

### F1 — `apply_to_basic` est du dead code marqué `#[allow(dead_code)]`
**Sévérité : S3 (dette)**

**Le fait** — `fast_math.rs:80-85` :
```rust
#[allow(dead_code)]
pub(in crate::hir_codegen) fn apply_to_basic(value: BasicValueEnum<'_>, mode: FpMode) {
    if let BasicValueEnum::FloatValue(fv) = value {
        apply_to_float(fv, mode);
    }
}
```
`grep` sur tout le workspace ne trouve aucun appelant : la seule occurrence
de `apply_to_basic` est sa propre définition. Le `#[allow(dead_code)]` masque
explicitement l'avertissement du compilateur.

**Pourquoi c'est un risque** — Du code mort « public » (visibilité
`pub(in crate::hir_codegen)`) avec un doc-comment qui décrit un usage
hypothétique (« callers that pass a generic value … can use this ») est une
fausse API : il suggère un point d'extension qui n'existe pas, et le
`#[allow]` neutralise le garde-fou qui le signalerait. C'est de la dette qui
grossit la surface à maintenir sans contrepartie.

**Correction proposée (iso-sémantique)** — Supprimer la fonction
`apply_to_basic` et son `#[allow(dead_code)]`. Aucun comportement observable
ne change (zéro appelant). Si un point d'extension générique est voulu à
terme, il sera réintroduit avec son premier appelant réel (YAGNI).

---

### F2 — `lifetime.rs` passe un literal `""` au lieu de `labels::LL_NOOP`
**Sévérité : S3 (convention — CONV-006)**

**Le fait** — `lifetime.rs:90` et `lifetime.rs:107` :
```rust
let _ = builder.build_call(f, &[size.into(), slot.ptr.into()], "");
```
Les deux frères du module passent par la constante centralisée :
`memcpy_inline.rs:61` et `assume.rs:65` utilisent `labels::LL_NOOP`
(qui vaut précisément `""`, voir `labels.rs:40`).

**Pourquoi c'est un risque** — CONV-006 exige que toute string de label
remise à inkwell passe par une factory/const de `labels.rs`. Un `""` inline
est une incohérence locale : un futur `check_no_inline_ll_label.sh` durci, ou
un lecteur, ne distinguera pas ce `""` intentionnel (résultat void, pas de
nom requis) d'un oubli. Les deux autres fichiers du même répertoire montrent
la forme canonique — la divergence est purement cosmétique mais non
justifiée.

**Correction proposée (iso-sémantique)** — Importer `crate::labels` et
remplacer les deux `""` par `labels::LL_NOOP`. `LL_NOOP == ""` au bit près,
donc l'IR émise est identique. Aligne les trois émetteurs du module sur la
même convention.

---

### F3 — `emit_assume` / `emit_memcpy_inline` / `lifetime::emit_*` ne sont pas testés unitairement
**Sévérité : S3 (lacune de tests — CONV-032/033)**

**Le fait** — Sur les cinq fichiers du périmètre, seuls `fast_math.rs`
(3 tests sur `flags_for`) et `memcpy_inline.rs` (1 test : idempotence de la
déclaration) portent un `#[cfg(test)] mod tests`. Manquent :
- `assume.rs` : aucun test. En particulier la branche no-op
  `matches!(cond.get_zero_extended_constant(), Some(1))` (l.59) — la garde la
  plus subtile du fichier — n'est couverte par rien.
- `memcpy_inline.rs` : le test couvre la déclaration mais pas
  `emit_memcpy_inline` (l'attachement de l'attribut `align` sur Param(0)/Param(1),
  ni la branche `align <= 1` qui doit NE PAS attacher l'attribut).
- `lifetime.rs` : aucun test ; `emit_start`/`emit_end` (sentinelle `-1`,
  idempotence des décls) ne sont pas exercés directement.

La couverture e2e existe (le test IR `array_fill_dynamic_range_clamps_count_to_nonneg`
dans `idiom.rs`, le corpus de samples), mais pas le contrat unitaire de ces
helpers.

**Pourquoi c'est un risque** — CONV-032/033 : chaque unité doit couvrir le
happy path ET au moins un cas frontière. Sur `emit_assume`, le no-op
`assume(true)` et l'émission `assume(cond)` sont deux comportements distincts
non verrouillés ; une régression (p.ex. no-op étendu par erreur à la
constante `0`, ce qui supprimerait un `assume(false)` légitime marquant un
bloc inatteignable) passerait silencieusement. Sur `emit_memcpy_inline`, la
règle « pas d'attribut `align` si `align <= 1` » (l.67) n'a aucun garde-fou.

**Correction proposée (iso-sémantique, ajout de tests seulement)** —
- `assume.rs` : test que `emit_assume(const 1)` n'émet aucun call (compter les
  instructions) ; test que `emit_assume(cond non-const)` émet bien un
  `call @llvm.assume`.
- `memcpy_inline.rs` : test que `emit_memcpy_inline(..., align=8)` attache
  `align 8` sur les deux params ; test que `align=1` n'attache aucun attribut.
- `lifetime.rs` : test d'idempotence des décls `intr_start`/`intr_end`
  (calqué sur le test existant de `memcpy_inline`) et test que `emit_start`
  émet la sentinelle `i64 -1`.
Aucune ligne de production n'est touchée.

---

### F4 — `debug_assert!` redondant avec le `if` qui le suit
**Sévérité : S4 (info)**

**Le fait** — `memcpy_inline.rs:68-75` :
```rust
let kind = Attribute::get_named_enum_kind_id("align");
debug_assert!(kind != 0, "LLVM build does not expose `align`");
if kind != 0 {
    let attr_dst = cg.context.create_enum_attribute(kind, align as u64);
    ...
}
```
Le `debug_assert!(kind != 0)` panique en build debug si l'attribut n'existe
pas, puis le `if kind != 0` re-teste la même condition pour le build release.

**Pourquoi c'est un risque** — Léger : le `debug_assert!` est toléré
(CONV-023 autorise un harnais d'invariant debug-only) et la double-garde est
défensive. Mais la string `"align"` est un nom d'attribut LLVM hardcodé
dupliqué nulle part ailleurs ici, et le couple assert+if exprime deux fois la
même intention. Lisibilité : un lecteur peut croire que l'assert change le
flot release.

**Correction proposée (iso-sémantique)** — Optionnelle. Soit garder
uniquement le `if kind != 0` (le chemin release est déjà sûr : `align`
existe dans tout LLVM 18, et un `kind == 0` saute proprement l'attribut sans
corrompre l'IR — l'ABI par défaut s'applique). Soit garder l'assert et
documenter qu'il est purement un canari debug. Je recommande de conserver
les deux tels quels (coût nul, intention défensive claire) — finding listé
pour exhaustivité, pas pour action impérative.

---

### F5 — Symboles d'intrinsics hardcodés comme `const` locaux (NON un défaut)
**Sévérité : S4 (info — confirmation de non-violation)**

**Le fait** — `INTR_MEMCPY_INLINE = "llvm.memcpy.inline.p0.p0.i64"`
(`memcpy_inline.rs:25`), `INTR_ASSUME = "llvm.assume"` (`assume.rs:27`),
`INTR_LIFETIME_START/END = "llvm.lifetime.start.p0"` /
`"llvm.lifetime.end.p0"` (`lifetime.rs:33-34`).

**Analyse** — CONV-005 vise les symboles ABI runtime Axle (`__axle_*`) qui
doivent vivre dans `axle_common::abi`. Ces strings sont des noms
*d'intrinsics LLVM* mangés (suffixes de type `.p0.p0.i64`), pas des symboles
de la runtime Axle. Les centraliser dans `axle_common::abi` serait une
mauvaise localisation (L1 ne connaît rien de LLVM). Les garder en `const`
privées dans le module qui les déclare est le bon choix. **Aucune action.**
Listé pour fermer explicitement l'axe « strings hardcodées » : sur ce
périmètre il n'y a pas de violation CONV-005.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Action |
|---|---------|---------------|----------|--------|
| F1 | `apply_to_basic` = dead code `#[allow(dead_code)]` | `fast_math.rs:80-85` | S3 | Supprimer la fn |
| F2 | Literal `""` au lieu de `labels::LL_NOOP` | `lifetime.rs:90,107` | S3 | Utiliser `LL_NOOP` |
| F3 | Tests unitaires manquants (assume / memcpy_inline emit / lifetime) | `assume.rs`, `memcpy_inline.rs`, `lifetime.rs` | S3 | Ajouter tests |
| F4 | `debug_assert!` redondant avec le `if` suivant | `memcpy_inline.rs:68-71` | S4 | Optionnel |
| F5 | Symboles d'intrinsics LLVM en const locales | `*.rs` | S4 | RAS (sain) |

**Sûreté mémoire** : aucun S1, aucun S2. Le paramétrage des intrinsics
(longueur constante, alignement puissance-de-2 honnête, volatile=false,
sentinelle lifetime `-1`, non-overlap memcpy, clamp de count négatif côté
`idiom.rs`) est correct et les invariants critiques sont gardés exactement
une fois. Les corrections proposées sont toutes de la dette (S3/S4) et
strictement iso-sémantiques.
