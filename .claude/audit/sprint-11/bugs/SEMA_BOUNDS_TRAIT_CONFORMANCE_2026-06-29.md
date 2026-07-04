# Bugs — Bounds & conformance trait — reliquat

Fixed items removed (S2-002/003/004, S3-001, S2-001 call-site). Living état :
`.claude/roadmap/remaining.md` §0.05.

## Ouvert

### S2-001 impl-side + S3-002 🟠 — `impl.throws ⊆ contract.throws` non enforcé (LANDMINE)
`crates/axle_sema/src/hir_checks/trait_conformance.rs` : `check_class_against_trait` ne vérifie
pas qu'un impl ne lance pas *plus* d'exceptions checked que le contrat du trait — la non-silence
des exceptions checked est donc défaite pour un membre de trait, et `class_conforms` (voie de
borne structurelle S3-002) hérite la cécité.

**Tenté 2× puis reverté** (par `TypeId` la 1ʳᵉ fois, par **nom** la 2ᵉ). Cause racine confirmée :
les contrats de traits stdlib sont **synthétisés** (`Closeable`, `InputStream`, `Channel`, …) et
leur `throws` de méthode est **vide** au point où les impls sont vérifiés — les throws de méthode
de trait ne survivent pas au pipeline prédiscovery/metadata (`synthesize_trait` lit
`m.throws`, vide en prédiscovery build). Résultat : tout impl `close() ! IOException` est rejeté
comme sur-lançant → **casse la stdlib entière**.

**Prérequis avant ré-activation** : capturer les throws de méthode de trait à travers toute la
chaîne (prédiscovery `build.rs` + export metadata `HirTraitMethodExport.throws` + `synthesize_trait`),
de sorte que le contrat synthétisé porte son vrai `throws`. Alors un check **par nom**
(réutiliser `exception_check::{thrown_name_chain,is_checked}`, jamais par `TypeId`) est sûr.
