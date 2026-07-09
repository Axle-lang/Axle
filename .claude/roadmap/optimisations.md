# Optimisations — feuille de route

> Issue de l'audit IR de `tests/debug/intensive.axle` (post-uninit_alloc).
> État baseline : -O2 = 113.31 ms (20 warmups, 20s budget par variante).
>
> Convention : tout l'algorithmique vit dans `axle_sema` ; `axle_codegen`
> ne fait que retranscrire le HIR vers LLVM. Les passes ajoutées
> respectent ce contrat.

---

## ⛔ S1 — Gros leviers (impact bench mesurable, > 5 ms)

### S1.1 — Saturating reduction → i64 accumulator (range analysis required)

**Pattern observé** dans 4 boucles chaudes (Pass B/D/E) :
```
acc += x;
if (acc > 1e9) { acc -= 1e9; }
```

**Problème** : le `select` issu du clamp crée une dépendance loop-carried
sur `acc` → LLVM rejette la vectorisation (cost model). Pour 50M
itérations × 4 ns/iter scalaire ≈ **200 ms théoriques**, c'est la
**dominante du bench**.

**Fix** : prouver via range analysis que `acc + x ≤ acc + max_x < 2e9`,
tenir l'accumulateur en `i64` à l'intérieur, clamper une seule fois en
sortie de boucle.

- **Sous-système** : `axle_sema/analysis/range.rs` (nouveau)
- **Effort** : ~1 semaine (range analysis = chantier transverse)
- **Gain estimé** : **−30 à −50 ms**
- **Statut** : non implémenté, multi-session

### S1.1b — Bounds-check elimination sur index k-mer (même range analysis)

**Pattern observé** (`nucleotides.axle`, IR -O2) : les checks des lectures
de range (`seq[idx]`, `seq[idx+7]` sur un tableau de longueur connue et un
`idx` de `for-of 0..N`) sont **tous éliminés** (37→5). Les 5 survivants
gardent `count[k] = count[k] + 1` où `k = Σ seq[i]·cᵢ` est un index k-mer :
en range **seulement si** `seq[i] ∈ [0,3]` — le masque `& 3` posé à
l'écriture est perdu à travers le store/load, donc LLVM ne peut prouver
`k < len` et laisse un `icmp ugt k, len-1 → axle_panic_oob` par histogramme.

**Fix** : consommateur direct de `analysis/range.rs` (S1.1) — inférer la
plage des éléments d'un tableau dont **toute** écriture est masquée /
constante (soundness : pas d'alias échappant, pas d'écriture partielle),
propager `[0,3]` au read, faire l'arithmétique de range sur `k`, et stamper
`BoundsCheckPolicy::Skip` quand `max k < len`.

- **Sous-système** : `axle_sema/analysis/range.rs` (nouveau, partagé S1.1) +
  `hir_analyses` bounds (`BoundsCheckPolicy`)
- **Effort** : intégration après S1.1 (le gros est la range analysis)
- **Gain estimé** : 5 checks × ~34M × 5 boucles — modeste (compare+branch
  bien prédit, n'empêche pas la vectorisation : histogramme = scatter
  non-vectorisable de toute façon)
- **Statut** : bloqué sur S1.1 ; **les 5 checks actuels sont CORRECTS** (ne
  pas les retirer sans la preuve de range — ce serait non-sound)

### S1.2 — Cache-miss-aware unroll (Pass C strided hash)

**Pattern observé** (lignes 341-367 de l'IR -O2) :
```
for.body65: ... bigArr[pos] avec pos = pos+7919 mod N ...
```
Codegen actuel : 2× unroll → 2 chargements en vol.
Réalité : chaque accès ≈ 150 cycles cache miss → MLP optimal 8-16.

**Fix** : extension de `auto_hint.rs` pour détecter `arr[non-affine-idx]`
(présence d'un `add stride` + `select wrapping`) et stamper
`!llvm.loop.unroll.count = 8`.

- **Sous-système** : `axle_codegen/hir_codegen/loops/auto_hint.rs`
- **Effort** : 2-3h
- **Gain estimé** : **−15 à −25 ms** sur Pass C (~50 ms actuels)
- **Statut** : à implémenter

### S1.3 — Software prefetch sur indirection (Pass E histogram)

**Pattern observé** (lignes 431-456 de l'IR -O2) :
```
load(bigArr[i]) → compute bin → load+store(hist[bin])
```
4 dépendances chaînées + cache miss probable sur `hist[bin]`.

**Fix** : sema détecte `arr2[f(arr1[i])]`, précalcule le bin pour
`i + K`, insère `@llvm.prefetch(hist + bin_at_iter_N+K)`.

- **Sous-système** : `axle_sema/transforms/prefetch.rs` (nouveau)
- **Effort** : 6-8h
- **Gain estimé** : **−5 à −10 ms** sur Pass E
- **Statut** : à implémenter

---

## 🟥 S2 — Optims classiques

### S2.1 — Outer unroll cap (anti-bloat)

**Pattern observé** : le `for pass of 0..5 { sum 10M }` est fully
unrolled → 5 copies du body 4×-unrollé = ~190 lignes IR pour 0% perf.

**Fix** : auto-hint `unroll(disable)` sur outer-loops de petit count
(≤8) qui contiennent une inner-loop > 5 statements.

- **Sous-système** : `axle_codegen/hir_codegen/loops/auto_hint.rs`
- **Effort** : 30min
- **Gain** : 0% perf, -190 lignes IR, -0.5 KB binaire
- **Statut** : à implémenter

### S2.2 — Loop fusion `fill + consume`

**Pattern observé** : `for.body31` (bigArr fill) puis `for.body47`
(sumSink += bigArr[i]) parcourent les mêmes 10M indices → 40 Mo de
cache miss inutiles sur la 2e boucle.

**Fix** : sema détecte `for(i){ a[i]=…} ; for(i){ … a[i] …}` avec
mêmes bornes, fusionne si pas de dépendance globale.

- **Sous-système** : `axle_sema/transforms/loop_fusion.rs` (nouveau)
- **Effort** : 6-8h
- **Gain estimé** : **−10 à −15 ms** total (bigArr + bigArr2)
- **Statut** : à implémenter

### S2.3 — srem Granlund HIR-level

**Pattern observé** : 4 `srem` avec diviseur constant non-pow2
(`% 1000000`, `% 100`, `% 2500000`).
À -O2+, LLVM le fait au backend. À -O0, `srem` reste tel quel
→ 25 cycles vs 5-8 cycles avec Granlund.

**Fix** : extension de `strength_reduce.rs` pour `srem x, C` constant
non-pow2 → séquence Granlund en HIR.

- **Sous-système** : `axle_sema/transforms/strength_reduce.rs`
- **Effort** : 2-3h
- **Gain estimé** : 0% à -O2, **−5 à −10 ms à -O0**
- **Statut** : à implémenter

### S2.4 — `noalias` / `nofree` sur les malloc internes

**Pattern observé** : `%malloc.arr29 = tail call align 4 ptr @malloc(...)`
sans attribut `noalias` côté retour.

**Fix** : codegen attache `noalias` sur les call sites de `@malloc`
quand sema sait que le résultat ne s'évade pas.

- **Sous-système** : `axle_codegen/hir_codegen/aggregates/array.rs`
- **Effort** : 1h
- **Gain** : marginal (~0.5%) mais hygiène IR
- **Statut** : à implémenter

### S2.5 — `!range` metadata sur srem outputs

**Pattern observé** : `srem i32 %x, 1000000` puis `abs` ; aucun
`!range !{i32 -999999, i32 1000000}` n'est attaché.

**Fix** : codegen calcule la plage statiquement, attache `!range`.

- **Sous-système** : `axle_codegen/hir_codegen/optimization/range_md.rs`
- **Effort** : 1h
- **Gain** : marginal, conditionne S1.1
- **Statut** : à implémenter

### S2.6 — SIMD reduction explicite (gate sur S1.1)

**Pattern** : sans range analysis, on ne peut pas déclamper. Mais on
peut émettre du SIMD partiel : 4 accumulateurs scalaires en parallèle
(unroll-and-jam manuel + reduction finale).

- **Sous-système** : `axle_sema/transforms/reduction.rs` (nouveau)
- **Effort** : 4h après S1.1
- **Gain estimé** : 2-3× combiné avec S1.1
- **Statut** : bloqué sur S1.1

---

## 📊 Synthèse priorisée

| Pass | Effort | Gain estimé | Risque | Ordre |
|------|--------|-------------|--------|-------|
| S2.4 noalias | 1h | marginal | bas | 1 |
| S2.5 !range srem | 1h | marginal | bas | 2 |
| S2.1 outer unroll cap | 30min | 0% (-190L IR) | bas | 3 |
| S2.3 srem Granlund | 2-3h | -O0 only | moyen | 4 |
| S1.2 cache-miss unroll | 2-3h | **−15 à −25 ms** | moyen | 5 |
| S2.2 loop fusion | 6-8h | **−10 à −15 ms** | élevé | 6 |
| S1.3 prefetch | 6-8h | **−5 à −10 ms** | élevé | 7 |
| S1.1 range + sat | ~1 sem | **−30 à −50 ms** | très élevé | 8 |
| S2.6 SIMD reduce | 4h après S1.1 | (combiné) | dépend | 9 |

**Méthodologie** : pour chaque pass, on benche systématiquement avec
`--min-seconds 15 --warmup 15`. Toute régression empirique fait revert.

## Convention d'architecture

- **Détection / décision** : 100 % `axle_sema/transforms/*` ou
  `axle_sema/analysis/*`.
- **Émission LLVM** : `axle_codegen/hir_codegen/*` se contente de
  retranscrire le HIR/HirProgram annoté.
- **Tests unitaires** : chaque pass sema apporte ses fixtures HIR.
- **Bench** : `--min-seconds 15 --warmup 15` minimum pour valider.
