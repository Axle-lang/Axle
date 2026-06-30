# Audit complet des problèmes — `sema` / `codegen`

> **Date** : 24 juin 2026
> **Rapport** : 01 / 06 — inventaire exhaustif et sourcé. Le *quoi* et le *pourquoi*.
> **Sévérités** : **S1** crash / sûreté-mémoire · **S2** drift de contrat ou miscompile latent · **S3** convention / dette de test · **S4** info.

---

## Légende

```
  ┌─────┐  bloc / module                 ──▶  flux de données / « dépend de »
  └─────┘                                 ◆    source d'autorité unique
  [Lx]     couche d'architecture          ✗    duplication / dispersion / état illégal
  «read»   accès lecture seule            ✓    invariant gardé
  ⟂        transform mutant interleavé dans un bloc de checks
```

---

## 0. Méthode

Un finding n'est retenu que s'il est sourcé `fichier:ligne`, mesurable, et non couvert par un
watchdog vert. Volumétrie (production hors tests) : `axle_sema` 276 fichiers ~68 300 L,
`axle_codegen` 190 fichiers ~35 400 L, `axle_hir` 42 fichiers ~12 000 L. Découpage en fichiers
**déjà excellent** (aucun fichier de prod > 450 L). Le problème : la **dispersion d'un concept**.

---

## 1. [S2] Le routage de passes est réimplémenté trois fois

Le concept *« exécuter une liste ordonnée de passes sur le `HirProgram` »* existe en **trois
incarnations indépendantes**.

### 1.1 Checks bloquants — `hir_builder/pipeline/checks_run.rs` (385 L)

```
trait HirCheck { id(); run(p, errors); requires(); should_run(flags) }
  ├─ 15 structs vides + 15 blocs impl quasi identiques
  ├─ enum CheckId (15 variantes)
  ├─ CheckId::as_str() (15 bras — RECOPIE la liste)            ✗
  └─ registry() -> Vec<Box<dyn HirCheck>> (15 Box::new — RECOPIE) ✗
```

15 `impl HirCheck` ; trois listes parallèles à synchroniser à la main ; ~210 L de gabarit.

### 1.2 Analyses — `hir_analyses/mod.rs::run_all`

```rust
analysis!("may_throw", may_throw::compute(program));
program.analyses_run.may_throw = true;            // ← flip manuel
…  (répété 23 fois ; + 1 flip isolé à orchestrate.rs:394)
```

23 `analysis!` + 23 flips manuels. Risque : oubli silencieux du flip, désynchronisation
label↔champ.

### 1.3 Transforms — `hir_passes/pipeline.rs`

```rust
struct TransformsToggle { const_fold: bool, … }   // 13 champs bool
if t.const_fold { timed(prof, "const_fold", 2, || const_fold::fold_program(program)); }
…  (≈15 slots if-gardés ; ordre encodé dans le corps)
```

13 toggles ; l'ordre est du code impératif, pas une donnée.

### 1.4 Synthèse

```
                  CONCEPT UNIQUE : « séquence ordonnée de passes »
        ┌──────────────────────────┼──────────────────────────┐
   checks (15)                 analyses (23)               transforms (13)
   ordre : Vec<Box> ◆          ordre : appels ✗            ordre : if ✗
   garde : assert_topological  garde : flip faible ✗       garde : aucune
   ⇒ 51 passes, 3 mécaniques, 3 façons de se tromper d'ordre.
```

> **S2** : l'ordre des passes est l'invariant le plus critique d'un compilateur, gardé ici par
> trois dispositifs inégaux. → unifié par `axle_sema_pass` (rapport 02).

---

## 2. [S2] Le point fixe / dataflow est réinventé ~7 fois

Finding **nouveau** par rapport à la version précédente de cet audit. Plusieurs analyses et
checks **flow-sensitifs** réimplémentent chacun, à la main, un **solveur de point fixe monotone**
(worklist + treillis), sans moteur partagé.

### 2.1 Recensement sourcé

| Analyse / check | Fichier | Graphe | Treillis (codé à la main) |
|---|---|---|---|
| `may_throw` | `hir_analyses/may_throw.rs:150` | **graphe d'appel** | worklist `pop_front`, union des callees |
| `returns_owned_string` | `hir_analyses/returns_owned_string.rs` | graphe d'appel | propagation transitive |
| `subclass_closure` | `hir_analyses/subclass_closure.rs` | graphe d'appel | clôture transitive |
| `closeable_check` | `hir_checks/closeable_check.rs` | graphe d'appel | propagation |
| ownership flow | `hir_checks/ownership/flow/state.rs:80` | **CFG** | `State::meet` (treillis explicite) |
| `definite_assignment` | `hir_checks/flow/definite_assignment.rs:19` | CFG | intersection au join |
| `double_await` | `hir_checks/double_await.rs` | CFG | propagation flow-sensitive |

**Mesure** : ≥ 7 sites réimplémentent soit un **worklist sur graphe d'appel**, soit un
**treillis flow-sensitif sur CFG**. Aucun moteur partagé : `grep 'use.*dataflow\|use.*lattice'`
ne renvoie que des sous-modules locaux ; `state.rs:1` annonce *« Lattice state for the
flow-sensitive ownership tracker »* — un treillis **maison**.

### 2.2 Ce qui est dupliqué

```
  Ce que les ~7 sites refont, chacun à la main :        Ce qui est propre à chacun (légitime) :
  ──────────────────────────────────────────────        ──────────────────────────────────────
  • la boucle de point fixe (jusqu'à stabilité)          • le sens du treillis (ownership ? may-throw ?)
  • la file de travail / l'itération sur le graphe       • la fonction de transfert (que fait un nœud ?)
  • la jonction aux branches (meet / intersection)       • le graphe (CFG vs graphe d'appel)
  • la détection de convergence
```

La colonne de gauche **est** la mécanique de dataflow — générique, vraie pour tout langage. La
colonne de droite est la politique d'Axle. Aujourd'hui les deux sont mêlées dans chaque fichier.

### 2.3 Schéma — actuel vs cible

```
        ACTUEL (point fixe ×7)                          CIBLE (rapport 02 / 06)
  ┌──────────────────────────────┐            ┌──────────────────────────────┐
  │ may_throw : worklist maison ✗ │            │ [L2] axle_sema               │
  │ ownership flow : meet maison ✗│            │  may_throw = solve(callgraph, │  ◆ treillis = politique
  │ def_assign : intersect maison✗│            │              MayThrowLattice) │
  │ double_await : flow maison ✗  │            │  ownership = solve(cfg, Own…) │
  │ … (≥7, 0 réutilisation)       │            │        │ «use»                 │
  └──────────────────────────────┘            └────────┼──────────────────────┘
                                                        ▼
                                              ┌──────────────────────────────┐
                                              │ [L0] axle_sema_dataflow      │
                                              │  Lattice · Transfer · solve  │  ◆ moteur générique
                                              │  + métriques de convergence  │
                                              └──────────────────────────────┘
```

> **S2** : chaque réécriture d'un solveur de point fixe est une occasion de bug subtil
> (convergence ratée, jonction incorrecte) sur du code de **sûreté** (l'ownership !). Un moteur
> unique, testé une fois, supprime cette classe d'erreurs. Détail : rapport 06.

---

## 3. [S2] La construction d'IR LLVM est couplée et dispersée

### 3.1 Mesure

```
  cg.mcg.builder.<build_*>(…)  ......... 219    cg.context.<…>  ......... 203
  use inkwell …  ....................... 123 fichiers (sur 190 ≈ 65 %)
  append_basic_block  93   position_at_end  103   build_conditional_branch  26   build_phi  11
  into_int_value()  95   into_pointer_value()  39
```

Presque deux tiers des fichiers codegen parlent inkwell directement. Exemple `stmt/if_stmt.rs` :
≈ 3 lignes de décision HIR pour ≈ 15 lignes de plomberie LLVM.

### 3.2 Helpers existants mal placés

`expr/diamond.rs`, `runtime/call_builder.rs`, `ctx/llvm_helpers.rs` factorisent déjà ces
patterns **mais** prennent `&mut ProgramCodegen` (qui embarque le HIR) → inutilisables hors
contexte Axle.

```
            ACTUEL (couplé)                                 CIBLE
  if_stmt / match_expr / loops ─▶ cg.mcg.builder    if_stmt / match_expr / loops ─▶ cg.ir()
  123 fichiers inkwell ✗                            ~12 fichiers inkwell (type mapping)
                                                              │ «use»
                                                    [L0] axle_codegen_llvm  (FnBuilder, ∅ HIR ◆)
```

> **S2** : bloque réutilisation, réécriture isolée, et simplification des lowerers.

---

## 4. [S2] États illégaux représentables dans le HIR

### 4.1 `HirIfStmt` — `else_block` ET `else_if` simultanément `Some`

`crates/axle_hir/src/stmt/payloads.rs:37` : 4 états dont **un illégal** `(Some, Some)`. 161
occurrences de `else_block`/`else_if` ; désambiguïsation verbatim `else_block.is_some() ||
else_if.is_some()` dans **3 fichiers**. Aucun helper `has_else()`.

### 4.2 `If` / `Ternary` — deux variantes, un payload

`crates/axle_hir/src/expr/mod.rs:218` : même payload `HirConditional`. Motif `If(_) | Ternary(_)`
× ~15. Un consommateur qui oublie un bras → miscompile latent.

---

## 5. [S3] Boilerplate et helpers manquants

| # | Doublon | Occurrences | Helper cible |
|---|---|---|---|
| 5.1 | `impl HirCheck` + `as_str` + `registry` | 15+1+1 | table `declare_passes!` (rapport 02) |
| 5.2 | flip `analyses_run.X` | 23 (+1) | hook `on_ran` (rapport 02) |
| 5.3 | `HashMap<TypeId, ()>` | 3 | `HashSet<TypeId>` (drop_insertion) |
| 5.4 | `#[allow(too_many_arguments)]` | 3 | struct de forme (range.rs:219, +2) |
| 5.5 | `.into_int_value()` / `.into_pointer_value()` | 95 / 39 | accesseurs typés `lower_int`/`lower_ptr` |

---

## 6. [S3] Frontières de phase sema implicites

`orchestrate.rs` propre (méthode < 40 L par phase), mais deux frontières implicites : **phase
2.5** (owned-string prep) et **phase 3.5** (`ffi_string_ownership`, `orchestrate.rs:392`, flip
isolé l.394). L'ordre réel n'est reconstituable qu'en lisant `run()` + les commentaires.

---

## 7. [S1/S2] Dette mémoire latente (consigne « aucune merde mémoire »)

Détail : rapport 05.

- **§7.1 [S1-lat]** `synth_dtor.rs:237-244` libère les champs **hérités** (sûr ssi codegen ne
  chaîne pas les dtors ; sinon double-free).
- **§7.2 [S2]** fuite owned-FFI-string **par itération** de boucle (`ctx/cleanup`, `var_decl.rs`).
- **§7.3 [S2]** fuite des locals possédés sur l'unwind d'`await` (`call_id: None`).

Cause commune : le contrat de libération n'est porté par **aucune structure unique**.

---

## 8. Carte de synthèse

```
            ┌───────────────────────────── axle_hir [L1] ─────────────────────────────┐
            │  HirIfStmt{else_block,else_if} ✗ §4.1    HirExprKind{If,Ternary} ✗ §4.2  │
            └──────────────────────────────────────────────────────────────────────────┘
                    ▲ «read»                                  ▲ «read»
   ┌───────────── axle_sema [L2] ──────────────┐    ┌──────── axle_codegen [L3] ────────┐
   │ checks_run : 3 listes ✗ §1.1               │    │ 123 fichiers inkwell ✗ §3.1       │
   │ run_all : 23(+1) flips ✗ §1.2              │    │ helpers couplés à PCg ✗ §3.2      │
   │ pipeline : 13 toggles ✗ §1.3               │    │ into_*_value ×134 ✗ §5.5          │
   │ ~7 points fixes maison ✗ §2                │    │ owned-ffi-string leak ✗ §7.2      │
   │ synth_dtor : champs hérités ✗ §7.1         │    └────────────────────┬──────────────┘
   └────────────────────────────────────────────┘                         │ await unwind ✗ §7.3
                    │                                                       ▼
                    └─── unifié par ───▶ KERNEL L0 (axle_sema_pass + axle_sema_dataflow + axle_codegen_llvm)
```

---

## 9. Tableau récapitulatif

| # | Finding | Sév. | Source | Mesure | Rapport |
|---|---|---|---|---|---|
| §1 | Routage de passes ×3 | **S2** | checks_run / run_all / pipeline | 15+23+13 | 02 |
| §2 | Point fixe réinventé ~7× | **S2** | may_throw:150, flow/state:80, def_assign:19, … | 4 call-graph + 3 CFG | 06 |
| §3 | Construction IR couplée+dispersée | **S2** | codegen/** | 219+203, 123 f. | 02 |
| §4.1 | `HirIfStmt` état illégal | **S2** | stmt/payloads.rs:37 | 161 / 3 verbatim | 02 |
| §4.2 | `If`/`Ternary` deux variantes | **S2** | expr/mod.rs:218 | ~15 | 02 |
| §5.1-5.5 | boilerplate + chaînage | S3 | divers | 15+23+3+3+134 | 04 |
| §6 | phases 2.5/3.5 implicites | S3 | orchestrate.rs:392 | 2 | 02 |
| §7.1 | synth_dtor champs hérités | **S1-lat** | synth_dtor.rs:237 | double-free cond. | 05 |
| §7.2 | fuite owned-ffi-string boucle | **S2** | ctx/cleanup, var_decl | fuite | 05 |
| §7.3 | fuite locals unwind await | **S2** | async_lowering | fuite | 05 |

---

## 10. Conclusion

Aucun finding ne fait rougir un watchdog : ils sont **distribués** ou **conditionnels**. Les
trois causes racines — routage triplé, point fixe réinventé, construction d'IR couplée —
appellent la même réponse : un **kernel L0 de trois crates**, détaillé au rapport 02 (et 06 pour
le dataflow).
