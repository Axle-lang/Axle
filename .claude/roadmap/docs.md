# Documentation 📚

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Dette documentaire interne restante.*

---

### 17. Documentation debt

Link, anchor, backticked-path, `file.rs:120` and symbol references are
gated by `cargo run -p axle_doccheck` over `.claude/docs/`, `docs/`, the
crate READMEs, `CONVENTIONS.md` and the four top-level pages — and over
every Rust file's comments (exceptions in `tools/doccheck.toml`). What is left is
content, not integrity — and `.claude/roadmap/` is **outside** the gate's
roots, so nothing checks the citations in this ledger.

**Shipped with no page of its own.** Each of these exists and is tested; a
reader of `docs/` finds no page that teaches it — which is the same thing as
absent from the point of view of somebody writing Axle. Measured against a real
17 k-line consumer, each cost that author a workaround:

- The **ternary** (`ExpressionKind::Ternary`, `parse_infix_ternary`, test
  `test_ternary`) is taught in no page of `docs/`. It now appears once, as a
  passing clause inside `docs/src/errors/error-handling.md`'s rule for what `?`
  binds to — a reader who wants the operator itself still has nowhere to go.
- **`p[i]` through a `ptr<T>`** has its own lowering
  (`crates/2-sema/axle_sema/src/hir_builder/expr/mem/collections.rs::index_access`
  on the read side, `access_grp/lvalue.rs::index_access_lvalue` on the write
  side — both gated on `unsafe` by E0707) and is in the CHANGELOG. The FFI
  page teaches the other spelling — step the address by `index × sizeof(T)`
  bytes — and never the sugar.
- **Static class vs free function**: the `Shared<T>` case is answered in
  `docs/src/language/conventions.md` (keep the state behind fields, the
  operations as free functions). The general rule is still unstated: nothing
  says which to reach for, and the answer is not derivable from either page.

- **Signed overflow wraps, and no page says so.** `+`, `-` and `*` past
  the type's range wrap, two's complement. The HIR carries the decision —
  `ArithExactness::Wrapping` is its `#[default]`, documented as "the operation
  wraps, as the language defines it"
  (`crates/0-base/axle_hir/src/verdict/arith.rs`) — and codegen emits the plain
  instruction unless sema proved the result exact. A reader arriving from a
  language where signed overflow is undefined, or from one that traps on it,
  finds no page that tells them which Axle chose. `/` and `%` are the documented
  exception: they trap.

- **Dual `ErrorCode` enums** :
  un `ErrorCode` de sema (family-numbered E0101…, W0101…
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

## §249 — Des pages contredisent le compilateur 🟡

Catalogue des contradictions **vérifiées dans le code**, chacune accompagnée du
site qui la tranche. Elles sont d'une autre nature que §53 : §53 tient les
**blocs de code**, ceci tient la **prose** — et une phrase fausse se lit
exactement comme une phrase vraie, ce qui est le coût entier de l'entrée.

Les pages de ce catalogue ont été remises d'aplomb ; au tableau ne restent que
les lignes dont le correctif appartient au **compilateur**, chacune gardant la
citation du site qui la tranche pour qu'une relecture qui change ce site voie ce
qu'elle invalide.

| Page | Ce qu'elle dit | Ce que le code fait | Qui a raison |
|---|---|---|---|
| `.claude/docs/language/declarations.md:53` | `volatile` : « PARTIAL — not observed by codegen » | le mot est lexé et parsé (`Token::Volatile`, `is_volatile` sur la déclaration de champ), puis jeté : sema écrit `is_volatile: false` en dur (`field_layouts.rs:152`, `type_def/mod.rs:161`) et codegen ne le lit jamais | le code — le mot n'est câblé nulle part : à **retirer** du langage, et la page avec lui |
| `docs/src/getting-started/hello.md` §Limitations, `docs/src/language/tour.md` §Limitations, `docs/src/language/pattern-matching.md` §Limitations | décrivent le **contournement** d'une erreur interne | les deux cas sont des diagnostics manquants (§262), et l'erreur interne est **confirmée au build** (`print: unsupported HIR type User(TypeId(13))`, `struct pattern scrutinee is not a pointer`) | le code |

**Ce qui bloque** : chaque ligne restante attend un correctif **dans le code**, pas
dans la prose, et rien de mécanique ne le prépare — retirer `volatile` (le token du
lexer, la branche du parser, le champ `is_volatile` de l'AST et ses sites, la ligne
de `declarations.md`), et produire les deux diagnostics manquants que §262 porte.

Le sujet voisin — les cinq traits réservés de `collections.axle` dont la doc
décrit un contrat que rien n'honore — vit déjà en `§241` (refactor.md), et n'est
pas dupliqué ici.
