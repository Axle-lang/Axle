# Audit de maintenance — `axle_sema` & `axle_codegen` (v2 — résiduel)

> Version mise à jour le 2026-05-03. Les ~50 items initiaux ont été
> majoritairement appliqués (cf. historique git sur `dev` :
> commits `52b13dd`, `244693a`, `7874869`, `d1dfd94`, `3c0789e`,
> `f676852`, `fcaf846`, `8dcf401`, `f6f05f9`, plus la rearchitecture
> sema/codegen antérieure).
>
> Ce document **ne liste plus que les items confirmés ouverts** par
> vérification fichier-par-fichier. Pour le contexte historique
> complet, voir l'historique git de ce fichier.

---

## Sommaire

1. [Synthèse](#1-synthèse)
2. [Bugs résiduels — sema](#2-bugs-résiduels--sema)
3. [Bugs résiduels — codegen](#3-bugs-résiduels--codegen)
4. [Performance résiduelle](#4-performance-résiduelle)
5. [Doublons résiduels](#5-doublons-résiduels)
6. [Refactors structurels (chantiers longs)](#6-refactors-structurels-chantiers-longs)
7. [Zones grises (limitations silencieuses)](#7-zones-grises-limitations-silencieuses)

---

## 1. Synthèse

| Axe | Sévérité | Items ouverts |
|---|---|---|
| Bugs sema (validations manquantes) | 🟡 élevée | 6 |
| Bugs codegen (resource / robustesse) | 🟢 cosmétique | 3 |
| Performance | 🟡 élevée | 2 |
| Doublons | 🟠 moyenne | 2 |
| Refactors structurels | 🟡 chantiers | 2 |
| Zones grises (limitations doc) | 🟡 docs | 15 |

> Aucun bug 🔴 critique ne reste ouvert : tous les items "UB possible /
> écriture perdue / leak runtime" ont été corrigés.

---

## 2. Bugs résiduels — sema

### 2.1 § 13.1.1 — `compound_assign` validation assignability

`crates/axle_sema/src/hir_builder/expr/assignment.rs::compound_assign`

`assign` (le `=` simple) appelle `is_assignable` ; `compound_assign` ne
le fait pas systématiquement pour tous les opérateurs. Conséquence :
`s += 42` sur une `String` peut être accepté alors que `s = 42` ne l'est
pas.

**Correctif** : factoriser un helper `assignable_or_diag(lvalue.ty,
rhs.ty, ctx, span)` partagé.

### 2.2 § 13.1.2 — `compound` bit-desugar : double évaluation du target

Pour `arr[expr_with_side_effect()] |= 1`, la lowering desugar vers
`arr[expr_with_side_effect()] = arr[expr_with_side_effect()] | 1` ;
`expr_with_side_effect` est évalué deux fois.

**Correctif** : binder le target dans un local frais avant le desugar.

### 2.3 § 13.1.3 — Mutability uniquement vérifiée pour `Identifier`

`expr/lvalue.rs::convert` — `Mutability::Const` testé pour
`Identifier(name)` seulement. `Field` / `Index` / `Deref` ne déclenchent
pas la vérification. (Le bug majeur "écriture perdue" est déjà bloqué
par `cannot_mutate_temporary_field`, mais le check `mut`/`const` n'est
pas uniformément appliqué.)

### 2.4 § 13.1.6 — `index_access` pas de diagnostic explicite

`expr/access.rs::index_access` (rvalue) accepte `5[0]` et tombe sur un
`peel_indexable` qui retourne `None` → fallback silencieux côté codegen.
Devrait émettre un E0001 span'd.

### 2.5 § 13.1.8 — `for_in` / `do_while` ne pushent pas `bounds_scope`

`stmt/loops.rs` — `while` et `for` pushent `bounds_scope` ; `for_in` et
`do_while` ne le font pas → `bounds::infer` neutralisé dans ces bodies.

### 2.6 § 13.1.12 — `assignability::is_assignable` permissif User↔User

`assignability.rs:111-113` — sans `class_base` callback, accepte
`User(StructA) → User(StructB)` toujours. Documenté "legacy / tests"
mais utilisé en production. Forcer vers `LowerCtx::is_assignable_in`
quand un ctx est disponible.

---

## 3. Bugs résiduels — codegen

### 3.1 § 13.2.9 — `target::host` fallback x86_64 silencieux

`crates/axle_codegen/src/target.rs:53-63` — archs non x86_64/aarch64
basculent silencieusement sur x86_64. Devrait au minimum `eprintln!`
un warning.

### 3.2 § 13.2.10 — `binary/object` resource leak

`crates/axle_codegen/src/binary/object.rs:67-93` — `temp_dir` n'est
nettoyé qu'en bas de fonction ; un `?` en court-circuit de
`compile_module_to_object` ou `link_to_executable` laisse le dossier.
**Correctif** : guard RAII.

### 3.3 § 13.2.11 — `abi_resolver::resolve_runtime` accepte clés inconnues

`crates/axle_codegen/src/abi_resolver.rs:70` — `other => other.to_string()`
laisse passer les typos. **Correctif** : `_ => return Err(internal_err(...))`.

### 3.4 § 13.2.12 — macOS triples potentiellement obsolètes

`target.rs:28-29` — `x86_64-apple-macosx10.7.0` /
`aarch64-apple-macosx11.0.0`. À vérifier sur LLVM 18+.

---

## 4. Performance résiduelle

### 4.1 § 4.1 — `may_throw::compute` O(N·D) au lieu d'O(N+E)

`hir_builder/may_throw.rs::compute` — fixpoint loop relit tous les
bodies à chaque itération. Pour des programmes typiques `D = 3-5`,
mais sur stdlib (centaines de fonctions) commence à se sentir.

**Correctif** : worklist sur le graphe d'appels inversé. Cf. audit
§ 4.1 originale (snippet pseudocode disponible dans l'historique git).

### 4.2 § 13.5.4 — `TypeIndices::compute` n'est pas mis en cache

`HirProgram` n'a pas de `type_indices: OnceCell<TypeIndices>`. Sema
(via `may_throw`, etc.) et codegen (via `program_codegen::compile`)
re-calculent à la demande. Pousser dans `HirProgram` réduirait le
travail global.

---

## 5. Doublons résiduels

### 5.1 § 13.1.15 — 4 copies de `signed_range_of` / `sized_int_range`

- `expr/literals.rs` (locale)
- `expr/arith_binary.rs` (locale, admis dans commentaire)
- `int_eval/mod.rs` (?)
- `int_eval/limits.rs::signed_range_of` (publique, cible canonique)

À router toutes vers `int_eval::limits`.

### 5.2 § 5 — Helpers communs dans `axle_hir`

Items 2-4 / 6-8 du tableau § 5 originale :
- `HirType::peel_pointer` à utiliser plus systématiquement
  (`exception_check::type_name`, etc.)
- `HirExpr::root_binding(&self) -> Option<RootBinding>` —
  factoriser le pattern présent dans `slot_class`,
  `flow::diagnostics::key_of`, `escape::mark_if_heap`
- `HirExprKind::is_allocation()` — petit helper booléen
- "match on `HirCallTarget` cas par cas" — trait dispatch ou table
- "build_alloca + store + load roundtrip pour params" — extraire en
  méthode `slot::ParamSlot`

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

## Conclusion

Le pipeline est **propre** sur les bugs critiques. Le résiduel
constitue :
- des validations sema manquantes faciles à ajouter (§ 2.x),
- des items de robustesse cosmétiques côté codegen (§ 3.x),
- deux optimisations perf bien identifiées (§ 4),
- deux doublons à factoriser (§ 5),
- des chantiers structurels longs (§ 6),
- des zones grises à documenter (§ 7).

Aucun de ces items ne bloque la production de code correct sur les
chemins testés ; ils représentent l'épaisseur de polish nécessaire
pour qualifier le pipeline comme "production-grade".
