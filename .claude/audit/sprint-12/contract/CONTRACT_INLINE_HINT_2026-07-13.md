# Contrat sema↔codegen — `inline_hint`

**Date:** 2026-07-13
**Lens:** CONTRACT du champ `HirFunction::inline_hint`. Comment sema stampe
`None`/`Hint`/`Always` (la « shape 4 » de la note perf sprint-11 : trivial ⇒
`alwaysinline`, honoré dès -O0), et comment codegen le traduit en attribut LLVM.
On audite : l'exhaustivité de la projection des variants, l'absence de
re-dérivation codegen (CONV-001/028), la sûreté du défaut, et le fait que la
garantie anti-récursion / anti-bloat vit **entièrement en sema**. Distinct de la
fiche sprint-11 `CONTRACT_HIRFUNCTION_FIELDS` (qui ne faisait qu'effleurer
`inline_hint` en F5). CONSOLIDATION — aucune édition.

---

## Résumé

Le contrat tient sur l'axe CONV-001 : **codegen ne re-inspecte jamais le corps**
— toute la décision (`is_trivial`, comptage de statements, exclusion des cycles)
vit dans la passe sema `inline_decision`. Trois observations structurent la
fiche :

1. **La projection des 3 variants est éclatée sur deux fichiers, sans garde
   d'exhaustivité** (F1, S3). `Always` → `inline_hint::apply_if_trivial`
   (`optimization/attrs/inline_hint.rs:29`, un `matches!`), `Hint` →
   `fn_attrs::apply` (`optimization/attrs/fn_attrs.rs:27`, un `matches!`),
   `None` → implicite. Un 4e variant (p.ex. un futur `Never`/`noinline`)
   compilerait sans erreur et **perdrait silencieusement son attribut** — aucun
   `match` exhaustif ne garde l'ensemble. Le même trou que F5 sprint-11, ré-ancré.
2. **L'enum ne peut pas exprimer `noinline`** (F2, S4). `InlineHint`
   (`function.rs:455-466`) est `None`/`Hint`/`Always` : le contrat est
   unidirectionnel — on peut forcer/suggérer l'inlining, pas le supprimer.
3. **La sûreté anti-récursion et anti-bloat est *sema-only* et invisible à
   codegen** (F3, S3). `Always` est appliqué **inconditionnellement** à tout
   niveau d'opt (y compris `-Oz`), et `always-inline` est dans le pipeline -O0
   (`config.rs:103`). Le seul garde-fou contre le hard-error LLVM
   « alwaysinline could not be inlined » (récursion) est la gate `!on_cycle`
   dans `decide` (sema). Codegen fait confiance aveugle.

Aucun S1/S2 : le défaut `None` est fail-safe, et la décision sema est correcte
aujourd'hui. Les frictions sont de la dette (projection éclatée, garde sema
sans défense en profondeur).

---

## Matrice de couverture

| Élément | Producteur (sema) | Consommateur codegen | Défaut sûr ? |
|---|---|---|---|
| `inline_hint: InlineHint` (`function.rs:351`) | `hir_analyses::inline_decision::run` — `f.inline_hint = decide(f, &recursive)` | `declare.rs:61` `apply_if_trivial` + `declare.rs:65` `fn_attrs::apply` | ✅ défaut `None` = aucun attribut (LLVM décide) |
| `Always` (trivial / ≤16 stmts, non-arène, hors cycle) | `decide` : `!on_cycle && (is_trivial || (!uses_arena && body_size ≤ INLINE_ALWAYS_STMT_THRESHOLD))` | `inline_hint.rs:29` `matches!(_, Always)` → `FN_ALWAYSINLINE` | ✅ jamais stampé sur une fn récursive (gate `!on_cycle`) |
| `Hint` (`inline` kw ou ≤5 stmts) | `decide` : `is_inline || body_stmt_count ≤ INLINE_HINT_STMT_THRESHOLD` | `fn_attrs.rs:27` `matches!(_, Hint)` → `FN_INLINEHINT` | ✅ hint mou, LLVM libre de refuser |
| `None` | `is_native \|\| is_async` (early) ou fall-through | aucun attribut | ✅ conservateur |
| Comptage `body_size` | `walk_hir_block` (`HirVisit`, exhaustif) | — | ✅ un nouveau `HirStmtKind` est compté automatiquement (CONV-028) |

Seuils SSOT : `INLINE_HINT_STMT_THRESHOLD = 5`, `INLINE_ALWAYS_STMT_THRESHOLD = 16`
(`axle_common::limits`). Pipeline -O0 : `"always-inline,mem2reg,sroa,simplifycfg"`
(`config.rs:103`) — l'`Always` est **le seul** inliner qui tire à -O0.

---

## Findings

### F1 — Projection éclatée sur deux `matches!` sans garde d'exhaustivité (S3)
`apply_if_trivial` (`inline_hint.rs:24-32`) et `fn_attrs::apply`
(`fn_attrs.rs:22-30`) sont deux appliers **séparés**, chacun avec un `matches!`
sur un unique variant. `declare.rs:61,65` les invoque tous deux, donc la
couverture des 3 variants est complète aujourd'hui. Mais aucun
`match f.inline_hint { … }` exhaustif ne garde l'ensemble, et l'enum n'est pas
`#[non_exhaustive]`. Ajouter un variant `Never` (pour émettre `noinline`) ne
casserait **rien** à la compilation : les deux `matches!` échoueraient
silencieusement, le nouveau variant perdrait son attribut. Contraste frappant
avec l'exhaustivité garantie des dispatchers HIR (CONV-003). Risque faible (enum
stable à 3 variants) mais c'est exactement le canal que CONV-003 ferme ailleurs.
**Reco :** un unique `match f.inline_hint` dans `declare` routant chaque variant
vers son applier, avec `Never => apply_noinline` à ajouter le jour venu.

### F2 — L'enum ne peut pas exprimer `noinline` (S4)
`InlineHint` n'a pas de variant `Never`. Le contrat inline est structurellement
unidirectionnel : sema peut forcer (`Always`) ou suggérer (`Hint`) l'inlining,
jamais le supprimer. Ce n'est pas un bug — c'est une limite de surface — mais
combinée à F1 elle explique pourquoi l'ajout futur d'un `Never` est un piège :
le premier réflexe (ajouter le variant) ne suffit pas, il faut aussi ajouter le
site de projection, que rien ne force.

### F3 — Sûreté anti-récursion / anti-bloat 100 % sema, codegen sans défense (S3)
`apply_if_trivial` malgré son nom **ne re-vérifie pas la trivialité** — il lit
seulement le stamp (`matches!(f.inline_hint, Always)`), puis LLVM honore
`alwaysinline` **inconditionnellement** à tout niveau d'opt, y compris `-Oz`
(le `always-inline` est dans `default<Oz>`). Deux conséquences :
- **Récursion** : une fn stampée `Always` **et** récursive ferait échouer LLVM
  (`alwaysinline` sur un appel qui ne peut être inliné = hard-error → abort du
  compilateur, sans diagnostic Axle). Le seul rempart est la gate `!on_cycle`
  de `decide` (sema, via `call_graph::recursive_functions`) plus le rejet de
  l'auto-récursion dans `is_trivial`. Codegen n'a **aucune** défense en
  profondeur : si un bug sema stampait `Always` sur une fn du cycle, le crash
  serait un abort LLVM opaque.
- **Bloat** : `Always` est stampé pour tout corps non-récursif, non-arène,
  jusqu'à **16 statements**, à tout niveau d'opt. Un helper de 16 lignes appelé
  depuis N sites est force-inliné partout même sous `-Oz`. Borné, mais le
  budget est invisible côté codegen.
**Reco :** documenter que l'invariant « `Always` ⇒ non-récursif » est
sema-only ; envisager un `debug_assert` codegen (harnais invariant) vérifiant
que `Always` n'atterrit pas sur une fn du cycle, pour transformer un futur bug
sema en assertion attrapable plutôt qu'en abort LLVM.

### F4 — Pas de re-dérivation codegen ; défaut fail-safe (info, contrat OK)
Grep confirmé : ni `apply_if_trivial` ni `fn_attrs::apply` ne marchent le corps
HIR — les deux détecteurs `is_trivial`/`body_size` vivent **uniquement** en sema
(`inline_decision.rs`), et le comptage ride `HirVisit` (CONV-028). CONV-001
respecté. Le défaut `None` (via `#[default]`) est fail-safe : sur le chemin
`errors` / `for_lsp` (où `run_analyses` ne tourne pas), toute fonction reste
`None` ⇒ aucun attribut inline ⇒ LLVM décide. Aucune fn non-stampée ne peut
devenir `Always` par accident.

### F5 — Nom trompeur `apply_if_trivial` (S4, cosmétique)
Le nom suggère une re-vérification de trivialité qui n'existe plus ; la fn
applique-si-stampé. Smell documentaire, pas fonctionnel. À renommer
`apply_stamped_always` le jour d'un refacto.

---

## Canaux de drift

| # | Canal | Mécanisme | Gravité | Atténuation |
|---|---|---|---|---|
| D1 | 3 variants ↔ 2 `matches!` sur 2 fichiers | pas de `match` exhaustif ; nouveau variant silencieux | S3 | enum stable ; `reviewer` |
| D2 | `Always` honoré inconditionnel ↔ garde `!on_cycle` sema | codegen sans défense en profondeur | S3 | `decide` gate le cycle ; `is_trivial` rejette l'auto-récursion |
| D3 | défaut `None` vs passe non exécutée | `run_analyses` gardé par `errors.is_empty()` ; `for_lsp` n'appelle pas codegen | (structurel) | fail-safe `None` |

---

## Synthèse

- **S1/S2 :** aucun. Le stamp est correct, codegen le lit sans re-dérivation, le
  défaut est fail-safe.
- **S3 :** **F1** projection éclatée non-exhaustive (un futur `Never` perd son
  attribut en silence) ; **F3** garantie anti-récursion/bloat sema-only sans
  défense codegen (un mauvais `Always` récursif = abort LLVM opaque).
- **S4 :** **F2** enum sans `noinline` ; **F5** `apply_if_trivial` mal nommé.

**Verdict :** contrat **respecté** (CONV-001/028 : codegen lit le stamp, ne
marche jamais le corps ; comptage via `HirVisit`). Priorité de consolidation :
unifier la projection en un `match f.inline_hint` exhaustif (ferme F1 et prépare
`Never`), puis ajouter un harnais invariant « `Always` ∉ cycle » côté codegen
(défense en profondeur pour F3).

**Confiance :** haute — enum, passe `decide`, seuils SSOT, pipeline -O0 et les
deux sites de projection tous tracés sur le code.
