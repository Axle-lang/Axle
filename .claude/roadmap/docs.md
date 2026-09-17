# Documentation 📚

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Dette documentaire interne restante.*

---

### 17. Documentation debt

Link, anchor, backticked-path, `file.rs:120` and symbol references are
gated by `cargo run -p axle_doccheck` over `.claude/docs/`, `docs/` and
`.claude/rules/` (exceptions in `tools/doccheck.toml`). What is left is
content, not integrity — and `.claude/roadmap/` is **outside** the gate's
roots, so nothing checks the citations in this ledger.

**Shipped and documented nowhere.** Each of these exists, is tested, and a
reader of `docs/` cannot find it — which is the same thing as absent from the
point of view of somebody writing Axle. Measured against a real 17 k-line
consumer, each cost that author a workaround:

- The **ternary** (`ExpressionKind::Ternary`, `parse_infix_ternary`, test
  `test_ternary`) appears in no page of `docs/`.
- **Parameter mutability**: every parameter is already mutable
  (`crates/2-sema/axle_sema/src/hir_builder/function/lower_param.rs` sets
  `Mutability::Mutable` unconditionally), and `mut p : T` parses. Two texts say
  the opposite — the comment in `hir_builder/expr/access_grp/lvalue.rs` and
  `.claude/docs/language/declarations.md`, which promises an E0004 on parameter
  reassignment. No `compile_fail` sample holds that promise, so the pages are
  what is wrong, and they are what a reader believed.
- **Field shorthand** `Name { x, y }` works (`parse_struct_init`), documented
  only in a module doc-comment.
- **`p[i]` through a `ptr<T>`** shipped in 0.7.1 and is in the CHANGELOG, not in
  the language pages.
- **`A | B` patterns and `if` guards** in `match` (`patterns.rs`) are in
  `docs/src/language/pattern-matching.md` but absent from the tour's `match`
  section, where a reader looks first.
- **Static class vs free function**: nothing says which to reach for, and the
  answer is not derivable from either page.

- **Dual `ErrorCode` enums** :
  `axle_diagnostics::code::ErrorCode` (family-numbered E0101…, W0101…
  + `legacy_name`, W-codes never emitted) coexists with
  `axle_sema::error::code::ErrorCode` (the E0xxx scheme the catalogue
  documents). Worth a consolidation decision.
- `language.md` documents the shipped hybrid error model (the "Hybrid error
  model" bullet — `! E` return sets, `?` propagation, inline `catch`, E0005 non-
  silence) and the E-code catalogue covers the diagnostics. The pending doc work
  is a dedicated `expr!`-capture-into-`Result` subsection, gated on §15.1.

---

## §53 — Aucun gate ne compile les blocs ` ```axle ` de `docs/` 🟡

`axle_doccheck` vérifie liens, ancres, chemins cités et noms de namespaces
fermés — il ne vérifie pas qu'un bloc ` ```axle ` compile, et c'est le seul
moyen qu'un exemple de prose ne redérive pas. Le corpus qui existe
(`tests/samples/`) prouve le langage, pas la documentation.

Le cas d'école : le chantier HTTP a réécrit deux exemples de
`docs/src/concurrency/` vers `HttpRequest` / `setTimeoutMillis` /
`client.send(req)` — les trois formes que le même CHANGELOG déclarait mortes
sous **Breaking** — et a ajouté qu'une URL `https://` lève, vingt-cinq lignes
sous un bloc qui en récupère trois. Les quatre exemples sont corrigés ; rien ne
tient la correction.

**Ce qui le bloque** : les blocs de `docs/` sont souvent des fragments (une
fonction sans `main`, un `use` implicite), donc le gate doit soit accepter un
marqueur qui exempte un fragment, soit envelopper chaque bloc dans un `main`
synthétique — et l'une des deux conventions doit être choisie avant d'écrire le
scanner. `web/apps/docs/src/content/prose/` n'est pas concerné : c'est un
artefact que `web/tools/gen-docs.mjs` régénère depuis `docs/src` au `prebuild`.

---

## §59 — L'inventaire `sema/tree.md` est compté à la main et dérive 🟢

[`.claude/docs/sema/tree.md`](../docs/sema/tree.md) s'annonce comme « un
inventaire factuel : chaque module, sa taille ». Les tailles et l'appartenance
sont écrites à la main, aucun outil ne les produit, et l'écart mesuré au
2026-09-07 sur `crates/2-sema/axle_sema/src` :

- **19 fichiers absents** de l'arbre alors qu'ils existent (`acquisition.rs`,
  `class_methods.rs`, `definition.rs`, `ledger.rs`, `rebound.rs`,
  `referenced_types.rs`, `realias.rs`, …) ;
- **2 lignes** qui nomment un fichier devenu un répertoire
  (`hir_builder/synthesis.rs`, `hir_passes/addr_taken.rs`) ;
- des compteurs faux par centaines de lignes (`hir_builder/` annoncé 47 677,
  mesuré 52 673 ; `may_throw.rs` annoncé 562, mesuré 726), et les deux tableaux
  de synthèse (« Volumetrics », « les dix plus gros fichiers ») avec eux.

C'est la forme de pourriture que CONV-038 nomme : un nombre mesuré qu'aucun
mécanisme ne tient redevient faux le lendemain, et il est lu avec confiance. La
taxonomie de la page — quel répertoire tient quoi, quelle famille de passes —
reste juste et reste ce qui a de la valeur.

**Deux sorties, à trancher.** Générer le bloc (un binaire de `7-dev/` qui lit
`test_region_lines`, le même compteur que `axle_internal_lint` `file-too-long`, et réécrit
la section entre ses barrières ` ``` `), ce qui rend les chiffres vrais et
re-vérifiables ; ou **retirer les chiffres** et garder l'arbre nu, ce qui rend
la page incapable de mentir. La première coûte un outil et une entrée de CI,
la seconde coûte la réponse à « combien de décisions y a-t-il », qui est la
raison d'être annoncée de la page.

**Le garde qui manquera** : quelle que soit la sortie, un `check_*.sh` qui
compare l'arbre au disque — sinon la prochaine dérive est la même, et elle ne
se voit qu'en la cherchant.
