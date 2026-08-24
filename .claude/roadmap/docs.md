# Documentation 📚

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Dette documentaire interne restante.*

---

### 17. Documentation debt

Link, anchor, backticked-path, `file.rs:120` and symbol references are
gated by `cargo run -p axle_doccheck` over `.claude/docs/` and `docs/`
(exceptions in `tools/doccheck.toml`). What is left is content, not
integrity — and `.claude/roadmap/` is **outside** the gate's roots, so
nothing checks the citations in this ledger.

- **Dual `ErrorCode` enums** :
  `axle_diagnostics::code::ErrorCode` (family-numbered E0101…, W0101…
  + `legacy_name`, W-codes never emitted) coexists with
  `axle_sema::error::code::ErrorCode` (the E0xxx scheme the catalogue
  documents). Worth a consolidation decision.
- `language.md` documents the shipped hybrid error model (the "Hybrid error
  model" bullet — `! E` return sets, `?` propagation, inline `catch`, E0005 non-
  silence) and the E-code catalogue covers the diagnostics. The pending doc work
  is a dedicated `expr!`-capture-into-`Result` subsection, gated on §15.1.
- `simd/auto-vectorize.md` points at [`README.md`](README.md) for what the
  pass does *not* cover (float negation, non-additive `min`/`max`
  reductions, shifted-index stencils, widening maps), but the ledger
  holds no such list — the enumeration lives in the page itself. Either
  the page owns the list and drops the pointer, or the pointer resolves
  to a real section; today it resolves to a file that answers something
  else.

---
