# Bugs — Project/import/merge

**Date:** 2026-06-29
**Lens:** Bug-hunt sur la couche `axle_project` (modèle de package, graphe d'import,
merge multi-fichiers en une unité de compilation). Cible : détection de cycles
(boucle infinie / stack overflow), duplication de symboles au merge, ordre de merge
déterministe (non-déterminisme → ids instables), propagation des erreurs
fichier-manquant / parse, canonicalisation de chemins (casse, symlink), collisions
d'espace d'ids entre fichiers fusionnés, robustesse du parsing `axle.toml`. Correction
visée : un mauvais ordre de merge → mauvaise attribution d'id → miscompile ;
divergence LSP/CLI. **Audit en lecture seule — aucune modification de code.**

Périmètre lu : `crates/axle_project/src/{lib,graph,manifest,model,merge,qualifiers,unit,workspace}.rs`,
recoupé avec `crates/axle_ast/src/declaration/use_decl.rs` (forme `UseTree`),
`.claude/docs/lsp/project-model.md`.

---

## Statut 2026-07-04

Passe de fix atterrie (HEAD `aa6419df`). Relecture finding par finding :

- **[S2-001] RÉSOLU** — commit `aa6419df`. `parse_file` (`crates/axle_project/src/graph.rs`) déballe désormais récursivement `UseTree::Group` (`:239`) et `UseItem::Nested` (`:246`), reconstruit chaque chemin complet et applique la même logique module-import / symbol-import qu'au cas `Leaf`. `use crate::{a, b};` pousse maintenant chaque module membre dans `deps` (CLI + LSP partagent ce code). Verrouillé par les tests `graph.rs` : `test_parse_file_group_use_pushes_each_module_dep` (`:425`) et `test_parse_file_unresolved_group_use_kept_no_deps` (`:461`). Corps analytique retiré ci-dessous.
- **[S3-001] RÉSIDUEL** — `blank_uses` : slice `bytes[start.max(pos)..end]` peut paniquer sur plage inversée (chemin LSP) ; le miroir CLI est plus tolérant. Durcissement défensif, conditionné à un span périmé/erroné. Conservé.
- **[S3-002] RÉSIDUEL** — récursion non bornée (`parse_file`/`visit`/`workspace::visit`) → stack overflow sur graphe profond généré/adverse. Cycles gardés (pas de boucle infinie) ; DoS uniquement. Conservé.
- **[S3-003] RÉSIDUEL** — slices `&src[..]` non alignés sur les frontières de char UTF-8 ; risque faible (spans ASCII cohérents avec la source). Conservé.
- **[S3-004] RÉSIDUEL** — `canon()` repli sur le chemin brut → clés de cache divergentes → double-merge (fenêtre TOCTOU étroite). Conservé.
- **[S3-005] RÉSIDUEL** — dégradation « manifest malformé » force `main.axle`, ignore `lib.axle`. Dégradation LSP, pas un crash. Conservé.
- **[INFO-001..004] RÉSIDUELS** — sig Debug fragile / filtre `main` par nom / chemin de cycle jusqu'au root / `crate::` avec entry custom. Qualité/robustesse mineure. Conservés.

Un finding résolu (S2-001, le seul S2). Aucun DIFFÉRÉ. Tous les S3/INFO sont des durcissements défensifs conservés. Rapport maintenu ouvert.

---

## Résumé

La couche est globalement saine pour ce qui concerne les **CONV bloquantes** :
aucun `.unwrap()` / `panic!` / `unreachable!` / `todo!` en production (les seuls
`.unwrap()` vivent sous `#[cfg(test)]`), aucun bloc `unsafe`, aucun `Span::dummy()`,
aucune dérivation de fait HIR (cette couche est en amont du HIR). `canon()`
échoue proprement (`unwrap_or_else`), les erreurs remontent en données typées
(`ResolveError`, `WorkspaceError`). Les détections de cycle (graphe d'import **et**
graphe de crates) terminent : pas de boucle infinie.

En revanche, **un bug de correction de merge réel** existe : les imports groupés de
**modules locaux** (`use crate::{a, b};`, groupes imbriqués) — pourtant dans la
grammaire (`use_decl.rs`) — ne sont **jamais résolus** par le walker du graphe, qui ne
traite que la forme `UseTree::Leaf`. Les modules visés sont silencieusement absents de
l'unité fusionnée → erreurs sema fantômes « symbole introuvable », ou pire, capture du
mauvais symbole homonyme. C'est le finding prioritaire (S2 : divergence
source ↔ unité compilée).

À côté : un risque de **panic de slice** dans le miroir LSP (`unit.rs blank_uses`) sous
chevauchement de plages, une **récursion non bornée** (parse_file / visit / workspace
visit) → stack overflow sur entrée profonde générée, et plusieurs robustesses de bord
(canon fallback, dégradation manifest malformé). Aucun S1.

Comptage : **1 S2**, **5 S3**, **4 INFO**.

---

## Findings

### [S2-001] ✅ RÉSOLU (commit `aa6419df`) — voir le bloc « Statut 2026-07-04 » en tête.

`parse_file` déballe désormais récursivement `UseTree::Group` (`graph.rs:239`) et
`UseItem::Nested` (`:246`), reconstruit chaque chemin complet et applique la même logique
module-import / symbol-import qu'au cas `Leaf` : `use crate::{a, b};` pousse chaque module
membre dans `deps` (CLI + LSP). Tests `graph.rs:425` + `:461`. Corps analytique retiré.

---

### [S3-001] unit.rs:85-95 — `blank_uses` : slice `&bytes[start.max(pos)..end]` peut paniquer si une plage est imbriquée/antérieure

```rust
for (start, end) in blank {
    let start = start.min(src.len());
    let end = end.min(src.len());
    if start > pos { out.push_str(&src[pos..start]); }
    for &b in &bytes[start.max(pos)..end] {           // ← ici
        out.push(if b == b'\n' { '\n' } else { ' ' });
    }
    pos = end.max(pos);
}
```

Si une plage ultérieure a `end < start.max(pos)` (chevauchement / imbrication :
plage A=(10,50) puis B=(20,30) après `pos=50`), alors `start.max(pos)=50 > end=30` →
`bytes[50..30]` → **panic « slice index starts at 50 but ends at 30 »**. Le miroir CLI
`merge.rs strip_uses` (l.43-52) ne fait **pas** ce sous-slice et se contente d'un
`if start > pos` : il ne paniquerait pas sur le même cas → **divergence de robustesse
défensive entre les deux miroirs**.

*(à confirmer : `suppressed_use_ranges` produit-il un jour des plages qui se
chevauchent ? Chaque plage est le `(start,end)` d'une déclaration `use` distincte,
donc disjointe en pratique ; le risque est conditionné à un span périmé/erroné — ce
que le code lui-même anticipe via le clamp `min(src.len())`.)* Robustesse manquante :
le clamp protège contre l'overrun mais pas contre l'inversion `end < pos`.

**FIX** : garder le blanc-fill sous la même garde que la copie
(`let from = start.max(pos); if end > from { for &b in &bytes[from..end] {…} }`),
alignant `unit.rs` sur la tolérance de `merge.rs`.

---

### [S3-002] graph.rs:165-274 (parse_file), 279-299 (visit), workspace.rs:201-227 (visit) — Récursion non bornée → stack overflow sur graphe profond

Trois descentes récursives sans limite de profondeur :

- `parse_file` se rappelle pour chaque dépendance locale (l.270-272) ;
- `graph::visit` (post-order) récurse par arête (l.292-294) ;
- `workspace::visit` récurse par dépendance de crate (l.217-223).

Les cycles sont gardés (`cache.contains_key`, `on_stack`/`done`, couleurs Gray/Black) —
donc **pas de boucle infinie**. Mais une **chaîne linéaire profonde** de fichiers
(`a use b; b use c; …`, N milliers) ou un graphe de crates très profond fait croître la
pile de O(profondeur) → **stack overflow** (abort du process, pas un diagnostic). Pour
un compilateur exposé à des projets générés/adverses, c'est un déni de service.

**FIX** : convertir en parcours itératif sur pile explicite, ou plafonner la
profondeur d'import avec un `ResolveError`/`WorkspaceError` dédié (limite dans
`axle_common::limits`, cf. CONV-007). Priorité basse en pratique (projets réels peu
profonds), mais c'est la seule voie de crash franc de la couche.

---

### [S3-003] merge.rs:43-56 & unit.rs:85-99 — Slice `&src[pos..start]` non aligné sur les frontières de char UTF-8

Les bornes `start/end` viennent de `u.span.start()/end()` (octets) stockées dans
`UseSite`, puis clampées à `src.len()` mais **pas** à une frontière de caractère. Un
slice `&src[pos..start]` sur un index tombant au milieu d'un caractère multi-octets
**panique** (« byte index N is not a char boundary »). En pratique les spans d'une
déclaration `use` retombent sur des frontières ASCII (`use`…`;`), et ils sont parsés à
partir **du même** `source` que celui qu'on slice (cohérence garantie dans `FileInfo`),
donc le risque est faible — mais le commentaire du code admet lui-même des spans
« stale or overrun » (chemin LSP avec buffer non sauvegardé). Le clamp protège
l'overrun, pas la frontière de char.

**FIX** : remplacer le clamp par une recherche de frontière (`str::floor_char_boundary`
quand stabilisé, ou vérifier `src.is_char_boundary(idx)` et reculer sinon) avant tout
slice. *(à confirmer : qu'aucun chemin LSP ne fournisse un `UseSite` issu d'un parse
d'une version différente de `info.source` — actuellement `parse_file` stocke source et
uses ensemble, donc cohérents.)*

---

### [S3-004] graph.rs:94-96 — `canon()` retombe sur le chemin brut en cas d'échec → clés de cache divergentes → double-merge (duplication de symboles)

```rust
pub fn canon(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}
```

Si un même fichier est atteint une fois par un chemin qui canonicalise et une fois par
un chemin qui échoue (TOCTOU : fichier transitoirement illisible/absent entre deux
`canonicalize`), les deux clés de cache diffèrent → le fichier est parsé **deux fois**
et concaténé **deux fois** dans l'unité → **symboles dupliqués** (erreur sema de
redéfinition, ou pire selon l'ordre). Fenêtre très étroite (les fichiers sont lus avec
succès juste après), donc probabilité faible, mais la dé-duplication du merge **repose
entièrement** sur la stabilité de `canon`. La canonicalisation gère correctement les
symlinks et la casse (FS insensible à la casse) tant qu'elle réussit.

**FIX** : journaliser/propager l'échec de canonicalisation comme `ResolveError` plutôt
que de retomber silencieusement sur le chemin brut ; ou normaliser le chemin de façon
déterministe (lexicale) en repli, jamais le chemin brut tel quel.

---

### [S3-005] model.rs:56-64 — Dégradation « manifest malformé » force `main.axle`, ignore `lib.axle`

Quand `Manifest::load` échoue, `discover_manifest` dégrade vers un modèle no-deps avec
`entry = <dir>/src/main.axle` **en dur** :

```rust
let Ok(manifest) = Manifest::load(d) else {
    let src = d.join(SRC_DIR);
    return Some(ProjectModel { entry: canon(&src.join(ENTRY_FILE)), root: canon(&src), … });
};
```

Pour un crate **lib** (seul `src/lib.axle` présent, pas de `main.axle`) au manifest
malformé : `entry` pointe sur un `main.axle` inexistant → `build_unit` teste
`model.entry.is_file()` (model.rs:165) → faux → l'entrée et **toute sa clôture
d'import** sont ignorées ; seul le buffer actif (`extra_roots`) apporte du contexte.
Dégradation, pas un crash, mais le LSP perd la résolution cross-fichier d'une lib au
manifest cassé (alors que le but affiché est « le manifest le plus proche possède
quand même le fichier »).

**FIX** : en repli, choisir l'entrée par présence (`lib.axle` si `main.axle` absent),
en réutilisant la logique de `Manifest::crate_kind`, plutôt que `ENTRY_FILE` en dur.

---

### [INFO-001] graph.rs:209 — Clé de dé-duplication des imports `Kept` basée sur le `{:?}` Debug de `UseTree`

```rust
let sig = format!("{}|{:?}", segs.join("::"), u.tree);
```

La signature de dé-duplication des imports stdlib gardés mélange le chemin et le
**Debug** de `UseTree`. Deux conséquences : (1) `use std::io::{a, b}` et
`use std::io::{b, a}` produisent des `{:?}` différents → tous deux gardés → import
dupliqué (sema tolère ou re-signale) ; (2) couplage fragile à la représentation Debug
de l'AST (un champ ajouté à `UseTree` change toutes les signatures). Pas un crash.
Note : ce n'est pas un site de diagnostic, donc hors CONV-008/009, mais l'usage de
`{:?}` comme clé sémantique est un *smell*.

**FIX** : dériver la signature d'une forme canonique (ensemble trié des symboles
importés), pas du Debug.

---

### [INFO-002] merge.rs:128-133 & model.rs:151-156 — Seul `main.axle` est filtré des dépendances ; un autre fichier d'une dep contenant `fn main()` collisionne

Le filtre anti-collision ne retire que le **nom de fichier** `main.axle` :

```rust
.filter(|f| f.file_name().map(|n| n != ENTRY_FILE).unwrap_or(true))
```

Une dépendance dont un fichier `tools.axle` (ou tout `*.axle` ≠ `main.axle`) définit
`fn main()` voit ce `main` fusionné dans l'unité → double `main` → erreur sema. C'est
un garde-fou par *nom de fichier*, pas par *présence de `main`*. Cohérent avec le
design (la dep est une lib, ne devrait pas avoir de `main`), mais incomplet.

---

### [INFO-003] workspace.rs:201-227 — Le chemin de cycle remonte jusqu'au root, pas seulement le segment du cycle ; doc « first repeats last » non garantie

`visit` empile chaque ancêtre lors de l'unwind (`path.push(self.nodes[idx].name)`), si
bien que `WorkspaceError::Cycle.path` peut contenir des crates **hors** du cycle (tous
les ancêtres entre le root et le nœud Gray). La doc du variant (workspace.rs:42-44)
affirme « first repeats last » — non garanti par cette construction. Cosmétique
(qualité du diagnostic), pas une faute de logique ; la détection elle-même est correcte
(coloration Gray/Black, termine).

---

### [INFO-004] merge.rs:142-147 vs model.rs:65-69 — `crate::` résout depuis le dossier de l'entrée, divergence possible avec un `entry` custom hors `src/`

`resolve_project` fixe `root = entry.parent()` (merge.rs:142-145) ; le modèle LSP fixe
`root = manifest.entry_path().parent()` (model.rs:65-69). Les deux coïncident pour le
layout standard (`src/main.axle` → root=`src`). Mais pour un `[package] entry =
"bin/tool.axle"`, `crate::` résoudrait depuis `bin/` au lieu de `src/`, des deux côtés.
Comportement cohérent CLI/LSP mais potentiellement surprenant. *(à confirmer : le
contrat attendu de `crate::` avec un `entry` custom — la doc project-model.md ne tranche
pas.)*

---

## Doublons

- **Recoupement avec les ~30 audits sprint-11 antérieurs (racine)** : ceux-ci portent
  (d'après l'index mémoire) sur codegen/runtime/refcount/sema. La présente couche
  `axle_project` (L3 front-end support, en **amont** du HIR) n'y est a priori pas
  couverte sous le même angle ; aucun doublon de finding identifié de visu (les audits
  racine n'ont pas été relus ici — *à confirmer* par recoupement si nécessaire).
- **Note mémoire « refcount shared aliasing sound »** : sans rapport (runtime), pas un
  doublon.
- **S3-001 / S3-003 (panics de slice)** : même *famille* (arithmétique d'octets sur
  `&str`) mais sites et causes distincts (inversion de plage vs frontière de char) — non
  fusionnés.
- **S3-002 (récursion non bornée)** : possible doublon d'une remarque générique
  « stack overflow / profondeur » d'un audit transverse antérieur (*à confirmer*) ;
  conservé car localisé précisément à 3 fonctions de cette couche.

---

## Synthèse priorisée

| # | Sév. | Site | Essence | Effet |
|---|------|------|---------|-------|
| S2-001 | ✅ RÉSOLU `aa6419df` | graph.rs:239,246 | `Group`/`Nested` déballés récursivement → chaque module membre poussé dans `deps` ; tests `:425`/`:461` | fait |
| S3-001 | 🟡 S3 | unit.rs:85-95 | slice `bytes[start.max(pos)..end]` si plage inversée | Panic process (chemin LSP) ; miroir CLI plus tolérant |
| S3-002 | 🟡 S3 | graph.rs:271,293 / workspace.rs:217 | récursion non bornée | Stack overflow sur graphe profond généré/adverse |
| S3-003 | 🟡 S3 | merge.rs:43-56, unit.rs:85-99 | slice non aligné frontière char UTF-8 | Panic possible sur span périmé/overrun |
| S3-004 | 🟡 S3 | graph.rs:94-96 | `canon` repli chemin brut → clés divergentes | Double-merge → symboles dupliqués (fenêtre TOCTOU étroite) |
| S3-005 | 🟡 S3 | model.rs:56-64 | dégradation manifest malformé force `main.axle` | Lib au manifest cassé : 0 fichier découvert via entrée (LSP) |
| INFO-001..004 | ⚪ | graph.rs:209, merge.rs:128, workspace.rs:209, merge.rs:142 | sig Debug fragile / filtre main par nom / chemin de cycle / `crate::` & entry custom | Qualité / robustesse mineure |

**Verdict bug-hunt** : aucun S1 (couche propre vis-à-vis des CONV bloquantes :
zéro unwrap/panic-family/unsafe/dummy-span en prod). **Le S2 (S2-001, imports groupés de
modules locaux) est corrigé** (`aa6419df` : déballage récursif `Group`/`Nested` dans
`parse_file`, tests `graph.rs`). Restent les S3 — durcissements défensifs (panics
conditionnels, récursion non bornée, dé-duplication par canon) : S3-001/003 vers `@dev`
(alignement des deux miroirs strip/blank), S3-002 en backlog `remaining.md`.
