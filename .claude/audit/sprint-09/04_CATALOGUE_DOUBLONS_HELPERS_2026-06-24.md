# Catalogue des doublons & helpers cibles — `sema` / `codegen`

> **Date** : 24 juin 2026
> **Rapport** : 04 / 06 — détection **massive** des doublons et appels chaînés répétés, avec pour chacun le helper / la classe et son emplacement. Couvre aussi : classes porteuses d'état, centralisation des constantes, simplifications syntaxiques.
> **Risque** : faible — refactors iso-sémantiques.
> **Méthode** : on ne factorise que ce qui est répété ≥ 3 fois (ou réimplémenté en variantes), sémantiquement identique, extractible sans coupler deux couches.

---

## 0. Tableau de tête — par volume

| # | Doublon / répétition | Occurrences | Cible | Emplacement | Gain |
|---|---|---|---|---|---|
| 1 | routage de passes (3 grammaires) | 15+23+13 | `Schedule` + `declare_passes!` | `axle_sema_pass` (L0) | −≈430 L |
| 2 | **point fixe / treillis (réinventé)** | **~7** | `Lattice`+`Transfer`+`solve` | `axle_sema_dataflow` (L0) | ~7 boucles → 1 moteur |
| 3 | `cg.mcg.builder.*` / `cg.context.*` | 219+203 | `FnBuilder` (classe) | `axle_codegen_llvm` (L0) | 123 → ~12 fichiers inkwell |
| 4 | `.into_int_value()` / `.into_pointer_value()` | 95/39 | `lower_int` / `lower_ptr` | `ProgramCodegen` | −chaînage, +intention |
| 5 | désambig. `else_block`/`else_if` | 161 (3 verbatim) | `has_else`/`else_branch` | `axle_hir` | dispersion → 1 |
| 6 | `If(_) \| Ternary(_)` | ~15 | fusion `Conditional` | `axle_hir` | risque éliminé |
| 7 | `impl HirCheck`+`as_str`+`registry` | 15+1+1 | table `declare_passes!` | `axle_sema` | −210 L |
| 8 | flip `analyses_run.X` | 23(+1) | hook `on_ran` | `axle_sema` | oubli impossible |
| 9 | `HashMap<TypeId,()>` | 3 | `HashSet<TypeId>` | `drop_insertion` | lisibilité |
| 10 | `#[allow(too_many_arguments)]` | 3 | struct de forme | local | −3 `#[allow]` |
| 11 | seal φ / guard / appel runtime | helpers couplés | `Diamond`/`Guard`/`CallSite` | `axle_codegen_llvm` | découplé |

Les # 1, 2, 3, 7, 8, 11 sont absorbés par le kernel L0 (rapports 02 / 06). Ce rapport détaille
les helpers **locaux** (# 4, 5, 9, 10) et les classes porteuses d'état.

---

## 1. Point fixe réinventé → moteur unique (#2)

Le plus gros doublon **sémantique** (pas seulement syntaxique). ~7 analyses réimplémentent un
solveur de point fixe (rapport 01 §2, détail rapport 06).

```
  may_throw (CG) · returns_owned_string (CG) · subclass_closure (CG) · closeable (CG)
  ownership flow (CFG, meet) · definite_assignment (CFG, intersection) · double_await (CFG)
        chacun : sa propre boucle de convergence + sa propre jonction                      ✗
  ──▶ axle_sema_dataflow::solve(graph, transfer) : la boucle UNE fois ; chaque analyse fournit
      seulement (Lattice, Transfer). Le meet d'ownership (state.rs:80) devient le join, verbatim.  ◆
```

> Doublon de **logique de sûreté** : chaque réécriture est un risque de bug de convergence /
> jonction. Le mutualiser supprime la classe d'erreurs. Migration : rapport 06 §5 (le plus subtil
> en dernier).

---

## 2. Appels chaînés répétés → accesseurs typés (#4)

```
  let c = cg.lower_expr(condition)?.into_int_value();     ← 95 sites
  let p = cg.lower_expr(e)?.into_pointer_value();         ← 39 sites
```

**Proposition** (sur `ProgramCodegen`, car prend un `&HirExpr` = politique) :

```rust
fn lower_int(&mut self, e: &HirExpr) -> Result<IntValue<'ctx>, CodegenError>;     // lower_expr + into_int_value
fn lower_ptr(&mut self, e: &HirExpr) -> Result<PointerValue<'ctx>, CodegenError>; // lower_expr + into_pointer_value
```

134 sites passent à `cg.lower_int(e)?`. Intention nommée ; point de patch unique si un
`into_*_value` sur une valeur mal typée doit devenir une erreur typée plutôt qu'un panic inkwell.

---

## 3. Désambiguïsation `else` dupliquée → helper HIR (#5)

`else_block.is_some() || else_if.is_some()` verbatim dans 3 fichiers ; paire manipulée à 161
endroits ; aucun helper.

```rust
impl HirIfStmt {
    pub fn has_else(&self) -> bool { self.else_block.is_some() || self.else_if.is_some() }
    pub fn else_branch(&self) -> Option<HirElseRef<'_>> { … }
}
```

Étape 0 sans risque ; cible finale = état illégal supprimé (`else: Option<HirElse>`, rapport 02
§6.1).

---

## 4. `HashMap<TypeId,()>` → `HashSet` (#9) · structs de forme (#10)

- **#9** : `drop_insertion/mod.rs` (≈ l.131/177/298) — `HashMap<_, ()>` = `HashSet` déguisé.
  `.contains_key(&t)` → `.contains(&t)`.
- **#10** : `loops/range.rs:219` (`emit_range_compare`, 8 args dont 7 = forme de boucle range) →
  `struct RangeHeader { … }` ; idem `preregister_signatures.rs:53` → `SignatureLowerCtx`,
  `free_function.rs:292`.

---

## 5. Classes porteuses d'état — appels chaînés (consigne explicite)

Le kernel fournit **trois** classes qui portent l'état dans `self` et exposent des appels
chaînés — application directe de la consigne :

```
  FnBuilder (axle_codegen_llvm)   ctx+builder+function dans le self
    fb.append(…).position(…).cond_br(…).branch_if_live(…)              ← chaînage d'émission
  Schedule (axle_sema_pass)       ordre+timing+gating+hook dans le self
    blocking_checks().run(p, errors, flags, prof)                      ← un appel
  Solution/solve (axle_sema_dataflow)  états+métriques dans le self
    let sol = solve(&graph, &transfer, Forward); sol.states ; sol.metrics
```

Ce sont exactement les « notions qui méritent une classe » : un état cohérent déplacé dans le
`self`, manipulé par appels chaînés.

---

## 6. Centralisation des constantes — état réel

**Déjà largement fait** (l'audit le constate pour ne pas réinventer) :

```
  Messages d'erreur codegen → axle_codegen::error::msg::*  (9 modules, 284 sites msg::*)  ◆
  Messages d'erreur sema    → SemanticError::* factories    (21 modules)                   ◆
  Symboles ABI              → axle_common::abi::*                                          ◆
  Labels LLVM               → axle_codegen::labels::* (LL_*)                               ◆
  Seuils partagés           → axle_common::limits::*                                       ◆
```

**Reliquat tracké** (`track_hardcoded_strings.sh`, informatif) : quelques fichiers ≤ 7 chaînes
locales (`alloc/transitions.rs`, `aggregates/array/alloc.rs`, `unsupported_features.rs`…) à
remonter au fil de l'eau dans les factories existantes. Pas une nouvelle infra. **Garde** :
`check_no_format_in_diag.sh` (déjà vert) maintient l'invariant.

---

## 7. Simplifications syntaxiques

```
  // match 2-bras réductible
  match opt { Some(x) => f(x), None => g() }     ──▶  opt.map_or_else(g, f)   (si pas d'effets)
  // let-if réductible à expression-valeur
  let else_bb = if has_else { Some(fb.append(L)) } else { None };  ──▶  has_else.then(|| fb.append(L))
  // + #9 (HashSet) et #4 (accesseurs typés)
```

Local, iso-sémantique ; réduit la surface où un bug se cache. Un `match` avec effets ne se réduit
pas en `map_or` sans soin.

---

## 8. Ordre d'application

```
  1. #9 HashMap→HashSet               (trivial)
  2. #5 helper has_else               (161 sites → 1)
  3. #10 structs de forme             (3 #[allow] retirés)
  4. #4 lower_int / lower_ptr         (134 sites)
  5. #1/#7/#8  routage → axle_sema_pass        (rapport 02 étapes 1-2)
  6. #3/#11    plomberie → axle_codegen_llvm   (rapport 02 étape 3)
  7. #2        point fixe → axle_sema_dataflow (rapport 02 étape 5, le plus risqué)
  8. #7-syntaxe simplifications                (au fil des migrations)
```

---

## 9. Conclusion

Les doublons de gros volume (#1, #2, #3) sont absorbés par le kernel L0. Les doublons locaux
(#4, #5, #9, #10) sont des helpers nommés posés au bon endroit — `axle_hir` pour le HIR,
`ProgramCodegen` pour le lowering typé, local pour les structs de forme. La centralisation des
constantes est **déjà solide** ; l'effort est de la maintenir. Le plus précieux doublon supprimé
est le **point fixe** (#2) : c'est de la logique de sûreté, mutualisée une fois pour toutes.
