# Sprint-11 — ce qui reste

> Campagne de consolidation `sema` / `codegen` / `runtime` (juin–juillet 2026).
> **Élagage : 9 août 2026.** Les blocs dont le résidu ouvert avait été extrait
> vers les ledgers vivants ont été retirés — c'est ce pour quoi l'extraction avait
> été faite.

Ce dossier ne garde que les fiches qui **portent encore leur propre résidu**,
c'est-à-dire celles qui avaient déjà été taillées à leurs points ouverts :

| Dossier | Contenu | Où vit l'état vivant |
|---|---|---|
| `bugs/` | quatre fiches sema/stdlib, déjà réduites à leurs constats ouverts | [`remaining.md`](../../roadmap/remaining.md) §0.05 |
| `perf/sema-hir/` | huit fiches, une par famille de passes HIR, chacune réduite aux points ouverts ou explicitement refusés, plus les faits qui cadrent le raisonnement | [`optimisations.md`](../../roadmap/optimisations.md) §« Sprint-11 perf — reste à faire » |

## Ce qui a été retiré, et où c'est parti

- **`contract/`** (douze contrats sema↔codegen) et **`codegen-bugs/`** (seize
  chasses au bug par sous-système) : leurs constats non fermés vivent dans
  [`remaining.md`](../../roadmap/remaining.md) §« Sprint-11 remediation —
  deferred/open », ligne par ligne, avec la raison du report. Le reste a été
  corrigé pendant la passe de remédiation.
- **`perf/{codegen,linker,runtime}/`** : leurs leviers non implémentés vivent dans
  [`optimisations.md`](../../roadmap/optimisations.md) §« Sprint-11 perf
  codegen/linker — reste à faire », chacun avec ce qui le bloque. La majorité des
  flags linker avaient déjà atterri.

Vérifié au moment de l'élagage : les deux constats S1 les plus lourds de la
campagne — le double-free par alias-puis-retour d'une string FFI (`let u = s;
return u;`) et par retour enveloppé (`return c ? s : t;`) — sont **fermés dans
l'arbre**. `ffi_string_ownership` pèle désormais les formes valeur au retour et
disqualifie la source d'un re-binding local-à-local. C'est pourquoi ils n'étaient
pas dans le ledger : seul le non-fermé y était monté.
