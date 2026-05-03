# Audit de maintenance — `axle_sema` & `axle_codegen` (v2 — résiduel)

> Version mise à jour le 2026-05-03 (passe de polish). Tous les items
> 🔴 / 🟡 « actionnables » du résiduel v2 ont été shipped sur `dev` :
>
> - sema § 2.1, 2.2, 2.3, 2.4, 2.5, 2.6
> - codegen § 3.1, 3.2, 3.3
> - perf § 4.1
> - doublons § 5.1
>
> Ne restent ouverts que des items **différés** (cosmétique / chantiers
> longs / chantier doc). Voir [§ 8 — Historique](#8-historique-des-items-clos)
> pour le détail des commits.

---

## Sommaire

1. [Synthèse](#1-synthèse)
2. [Bugs résiduels — sema](#2-bugs-résiduels--sema)
3. [Bugs résiduels — codegen](#3-bugs-résiduels--codegen)
4. [Performance résiduelle](#4-performance-résiduelle)
5. [Doublons résiduels](#5-doublons-résiduels)
6. [Refactors structurels (chantiers longs)](#6-refactors-structurels-chantiers-longs)
7. [Zones grises (limitations silencieuses)](#7-zones-grises-limitations-silencieuses)
8. [Historique des items clos](#8-historique-des-items-clos)

---

## 1. Synthèse

| Axe | Sévérité | Items ouverts |
|---|---|---|
| Bugs sema | ✅ | 0 |
| Bugs codegen | ⚪ différé | 1 |
| Performance | ⚪ différé | 1 |
| Doublons | 🟡 cosmétique | 1 |
| Refactors structurels | 🟡 chantiers | 2 |
| Zones grises (limitations doc) | 🟡 docs | 15 |

> Aucun bug 🔴 critique ni 🟡 actionnable ne reste ouvert sur sema /
> codegen. Le résiduel est purement structurel ou cosmétique.

---

## 2. Bugs résiduels — sema

*(aucun — § 2.1 → 2.6 closed, voir § 8.)*

---

## 3. Bugs résiduels — codegen

### 3.4 § 13.2.12 — macOS triples potentiellement obsolètes

`crates/axle_codegen/src/target.rs:28-29` — `x86_64-apple-macosx10.7.0` /
`aarch64-apple-macosx11.0.0`. À vérifier sur LLVM 18+.
**Cosmétique — différé** (pas de signal terrain, pas de blocage observé
en CI).

---

## 4. Performance résiduelle

### 4.2 § 13.5.4 — `TypeIndices::compute` n'est pas mis en cache

`HirProgram` n'a pas de `type_indices: OnceCell<TypeIndices>`. Sema
(`exception_check`) et codegen (`program_codegen::compile`) le
recomputent une fois chacun.

**Différé.** `TypeIndices<'hir>` borrows program data
(`class_by_name: HashMap<&'hir str, TypeId>`, `class_defs: HashMap<TypeId,
&'hir HirTypeDef>`) — un `OnceCell<TypeIndices<'static>>` sur
`HirProgram` créerait un cycle d'auto-référence non-trivial à
résoudre. Le bénéfice est marginal (2 calls/compile, pas par-call
hot-path) — un refactor en données *owned* (clonage des noms,
`HashMap<TypeId, usize>` au lieu de `&HirTypeDef`) coûte plus que ce
qu'il économise. À reconsidérer si une 3e site de calcul apparaît ou
si le profil pointe ce hot-spot.

---

## 5. Doublons résiduels

### 5.2 § 5 — Helpers communs dans `axle_hir`

Items 2-4 / 6-8 du tableau § 5 originale :
- `HirType::peel_pointer` à utiliser plus systématiquement
  (`exception_check::type_name`, etc.)
- `HirExpr::root_binding(&self) -> Option<RootBinding>` —
  factoriser le pattern présent dans `slot_class`,
  `flow::diagnostics::key_of`, `escape::mark_if_heap` (et désormais
  `lvalue::const_root_name`)
- `HirExprKind::is_allocation()` — petit helper booléen
- "match on `HirCallTarget` cas par cas" — trait dispatch ou table
- "build_alloca + store + load roundtrip pour params" — extraire en
  méthode `slot::ParamSlot`

**Cosmétique — différé pour passe dédiée.**

---

## 6. Refactors structurels (chantiers longs)

### 6.1 § 3.1 — `LowerCtx` god object

15-16 champs classables en 4 axes orthogonaux (output / naming /
fn-ctx / config). À éclater en 4 sous-structs (`NameTables`,
`ProgramSink`, `FnCtx`, `Config`) — cf. § 3.1 audit originale pour
le schéma cible. **XL effort**.

### 6.2 § 3.7 — `axle_sema/.../analyses/` folder

Déplacer `const_fold.rs`, `escape/`, `ownership/`, `exception_check.rs`,
`flow/`, `range_check.rs`, `return_type.rs`, `slot_class.rs`,
`may_throw.rs`, `inline_trivial.rs` sous `analyses/`. Pure organisation
de modules — **M effort** mais touche beaucoup de `mod.rs`.

### 6.3 § 8 — Découpage de fichiers volumineux

| Fichier | LOC | Découpage proposé |
|---|---:|---|
| `program_codegen.rs` | ~720 | `caches.rs` / `runtime_decl.rs` / `resolve.rs` / `lifecycle.rs` |
| `exceptions.rs` | 542 | `throw.rs` / `try_catch.rs` / `unwind.rs` |
| `loops/idiom.rs` | ~600 | À investiguer |

---

## 7. Zones grises (limitations silencieuses)

§ 13.4 — 15 comportements documentés "TODO / MVP / limitation" mais
sans diagnostic utilisateur. À soit documenter dans `docs/limitations.md`,
soit transformer en diagnostics.

| # | Symptôme | Fichier |
|---|---|---|
| L01 | `is_covered` (E0005) basé sur le nom seul, pas l'inheritance | `exception_check.rs` |
| L02 | `type_name` ne peel pas `Nullable` pour exception types | `exception_check.rs` |
| L03 | `lambda::check` ignore les hits sur generic params | `expr/lambda.rs` |
| L04 | `async_block` toujours typé `AsyncFuture<Unit>` | `expr/async_block.rs` |
| L05 | `Pointer(T)` AST → toujours `HeapOwned<T>` HIR | `types/mod.rs` |
| L06 | `try_resources` ne push pas `current_locals` | `stmt/exceptions.rs` |
| L07 | `super_call` aucune vérif d'être dans méthode/ctor classe enfant | `stmt/misc.rs` |
| L08 | `Downcast` rejeté codegen, mais sema émet `Reinterpret` | `casts.rs` |
| L09 | `pending::range_binary` pas optimisé pour const | `pending.rs` |
| L10 | `stdlib_handle_classes` méthodes spawn rejetées | `concurrency/spawn.rs` |
| L11 | `Lambda` / `Import` HirCallTarget → Unsupported | `calls.rs` |
| L13 | `match_expr::Binding` alloca pas cleanup post-arm | `match_expr.rs` |
| L15 | `assignability::pointer_wrapper_compatible` accepte `T ↔ HeapOwned<T>` | `assignability.rs` |
| L16 | `free` (stmt/misc) — aucune vérif type pointer-like | `stmt/misc.rs` |
| L17 | `inc_dec` accepte n'importe quel type (pas de check numérique) | `expr/assignment.rs` |

---

## 8. Historique des items clos

Items shipped depuis la rédaction initiale :

| Item | Description | Commit / fix |
|---|---|---|
| 2.1 | `compound_assign` validation assignability | f7ac344 — `assignment.rs:67-71, 89-93` |
| 2.2 | bit-compound desugar : double évaluation du target | 97a0221 — `CompoundOp::{Arith,Bit}` partagent le RMW codegen |
| 2.3 | mutability Field/Index/Deref non vérifiée | 42a2998 — `lvalue::const_root_name` + `ScopeEnv::mutability_of_*` |
| 2.4 | `index_access` diagnostic explicite | `collections.rs:185-191` (bounds::check_index_access) |
| 2.5 | `for_in` / `do_while` push `bounds_scope` | 68434fb |
| 2.6 | `is_assignable` User↔User permissif | 20a411a — bare default identity-only + threading via `&dyn Fn` |
| 3.1 | `target::host` warning x86_64 fallback | 64e3ee7 |
| 3.2 | `binary/object` resource leak (RAII guard) | af6c390 |
| 3.3 | `abi_resolver::resolve_runtime` rejette clés inconnues | 7366cfa |
| 4.1 | `may_throw` worklist O(N+E) | 77cdb74 — single body walk + inverse callgraph |
| 5.1 | 4 copies de `signed_range_of` consolidées | e19122a |

---

## Conclusion

Le pipeline est **propre** sur les bugs critiques **et** sur les
items de polish 🟡. Le résiduel est intégralement structurel ou
cosmétique :

- 1 item codegen cosmétique (3.4 macOS triples),
- 1 perf marginale différée (4.2 TypeIndices cache, blocked par self-ref),
- 1 chantier doublons (5.2 helpers axle_hir),
- 2 chantiers structurels longs (§ 6),
- 15 zones grises à documenter / instrumenter (§ 7).

Aucun de ces items ne bloque la production de code correct sur les
chemins testés.
