# Bugs — Bounds & conformance trait — reliquat

Fixed items removed (S2-002/003/004, S3-001, S2-001 call-site). Living état :
`.claude/roadmap/remaining.md` §0.05.

## Ouvert

### S2-001 impl-side + S3-002 🟠 — `impl.throws ⊆ contract.throws` non enforcé (LANDMINE)
`crates/axle_sema/src/hir_checks/trait_conformance.rs` : `check_class_against_trait` ne vérifie
pas qu'un impl ne lance pas *plus* d'exceptions checked que le contrat du trait — la non-silence
des exceptions checked est donc défaite pour un membre de trait, et `class_conforms` (voie de
borne structurelle S3-002) hérite la cécité.

**Tenté 2× puis reverté** (par `TypeId` la 1ʳᵉ fois, par **nom** la 2ᵉ). **Cause racine
pinpointée (2026-07-04)** : `Closeable` est défini dans `crates/axle_runtime/axle/lang.axle:53`
(`trait Closeable { fn close() : void ! IOException; }`), mais **`IOException` est défini dans le
*stdlib* `lang.axle`** (branche checked), compilé **après** le runtime. Donc pendant le **build
runtime** (`crates/axle_runtime/build.rs`, qui produit `runtime_meta.bin`), `! IOException` est un
forward-reference non résolu → `resolve_type` le lowerise en **`HirType::Unit`** (nom perdu, vérifié
par instrumentation : `close throws raw=[Unit]`). L'export runtime filtre `HirType::User(id)` → le
throws exporté est **vide**. `synthesize_trait` lit ce vide → le contrat `Closeable.close()`
synthétisé n'a aucun throws → tout impl `IOException` est rejeté sur-lançant.

**Fix (architectural, différé)** — deux voies :
1. **Rendre `IOException` résolvable au build runtime** : déplacer la racine `IOException` (au moins
   la racine checked) dans `axle_runtime/axle/lang.axle` à côté d'`Object`/`Throwable`/`Exception`.
   Alors `! IOException` → `User(IOException)`, l'export capture le nom, `synthesize_trait` peuple
   le throws. **Risque** : réorganise la cascade d'exceptions / le classement checked-vs-unchecked.
2. **Préserver le nom du throws non résolu** à travers la résolution de type + l'export (au lieu de
   le perdre en `Unit`). Plus profond (le HIR ne porte pas de nom de type non résolu).

Ensuite seulement, ré-activer le check impl-side **par nom** (`exception_check::{thrown_name_chain,
is_checked}`, jamais par `TypeId`) — logique déjà écrite et reverté, prête à revenir.
