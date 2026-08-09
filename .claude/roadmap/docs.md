# Documentation 📚

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Dette documentaire interne restante.*

---

### 17. Documentation debt

The sprint-02 STALE list is cleared (full `.claude/docs` ↔ code sync,
every area). Open items:

- **Dual `ErrorCode` enums** :
  `axle_diagnostics::code::ErrorCode` (family-numbered E0101…, W0101…
  + `legacy_name`, W-codes never emitted) coexists with
  `axle_sema::error::code::ErrorCode` (the E0xxx scheme the catalogue
  documents). Worth a consolidation decision.
- `language.md` documents the shipped hybrid error model (the "Hybrid error
  model" bullet — `! E` return sets, `?` propagation, inline `catch`, E0005 non-
  silence) and the E-code catalogue covers the diagnostics. The pending doc work
  is a dedicated `expr!`-capture-into-`Result` subsection, gated on §15.1.
- `simd/auto-vectorize.md` defers its not-covered list here — keep it
  in sync with `hir_passes::auto_vectorize` when the pass grows.

---
