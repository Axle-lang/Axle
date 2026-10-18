# Documentation 📚

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Dette documentaire interne restante.*

---

### 17. Documentation debt

Les liens, ancres, chemins cités et références `fichier.rs:120` sont gardés par
`cargo run -p axle_doccheck` sur `.claude/docs/`, `docs/`, les READMEs de crate,
`CONVENTIONS.md`, les quatre pages racine et les commentaires Rust. Ce qui reste
est du contenu, pas de l'intégrité. `.claude/roadmap/` est **hors** des racines du
gate : rien ne vérifie les citations de ce ledger.

**Fermé depuis le dernier audit** (ne pas rouvrir sans nouveau fait) :

- **Opérateur ternaire** : enseigné dans `docs/src/language/tour.md:441`.
- **Deux `ErrorCode`** : il n'existe plus qu'un `pub enum ErrorCode`
  (`crates/2-sema/axle_sema/src/error/code.rs`) ; `W0101` n'apparaît ni dans
  `crates/`, ni dans `docs/`, ni dans `.claude/docs/`.

**Shipped with no page of its own.** Chacun existe et est testé ; aucune page de
`docs/` ne l'enseigne.

- **`p[i]` through a `ptr<T>`** a sa propre lowering, gardée `unsafe` par E0707,
  et figure au CHANGELOG. La page FFI n'enseigne que la forme `index × sizeof(T)`
  octets (`docs/src/interop/ffi.md:436`).
  - **Où** `crates/2-sema/axle_sema/src/hir_builder/expr/mem/collections.rs`
    (`index_access`, lecture) ; l'écriture est donnée à `access_grp/lvalue.rs`,
    **chemin absent de l'arbre** (`> **À reconfirmer :** ` son nouvel emplacement).
  - **Ce qui bloque** : une section de page sur le sucre `p[i]` à `ptr<T>`.
  - **Garde** : aucune ; un `compile_pass` qui l'utilise tiendrait la forme.
- **Static class vs free function** : `docs/src/language/conventions.md` répond
  au cas `Shared<T>` (état derrière les champs, opérations en fonctions libres).
  - **Où** `docs/src/language/conventions.md`.
  - **Ce qui bloque** : la règle générale n'est écrite nulle part ; la réponse
    n'est dérivable d'aucune des deux pages.
  - **Garde** : aucune.
- **Le dépassement entier enveloppe** : `docs/src/internals/loop-and-idiom-rewrites.md:31`
  dit « Axle integer arithmetic **wraps** », mais aucune page de
  `docs/src/language/` ne le dit au lecteur. La décision est dans
  `crates/0-base/axle_hir/src/verdict/arith.rs` (`ArithExactness::Wrapping`).
  - **Où** `docs/src/language/` (absent), `crates/0-base/axle_hir/src/verdict/arith.rs`.
  - **Ce qui bloque** : une page utilisateur ; `/` et `%` font exception et
    trappent (> **À reconfirmer :** dans quelle page ce trap est écrit).
  - **Garde** : aucune.
- **Modèle d'erreur hybride et `expr!`** : le modèle `! E` / `?` / `catch` est dans
  `docs/src/language/`. La capture `expr!` vers un `Result` est une surface réservée.
  - **Où** `.claude/docs/north-star.md:77` (« Reserved surface »).
  - **Ce qui bloque** : `expr!` n'est pas implémenté ; la sous-section attendrait
    son implémentation. > **À reconfirmer :** la référence « §15.1 » ne résout
    dans aucune page de `.claude/docs/` ni de `docs/`.
  - **Garde** : aucune.

---

## §53 — Aucun gate ne compile les blocs ` ```axle ` de `docs/` 🟡

`axle_doccheck` vérifie liens, ancres, chemins cités et noms de namespaces
fermés — il ne vérifie pas qu'un bloc ` ```axle ` compile, et c'est le seul
moyen qu'un exemple de prose ne redérive pas. Le corpus qui existe
(`tests/samples/`) prouve le langage, pas la documentation.

Le gate **existe, non suivi** : `crates/6-tools/axle_cli/tests/integration/doc_blocks.rs`
(153 lignes, `test_every_documented_axle_block_compiles`). Il n'est **pas déclaré**
dans `crates/6-tools/axle_cli/tests/integration.rs` (zéro occurrence de
`doc_blocks`), donc il ne tourne pas. Sa convention est déjà écrite dans son
`//!` : chaque bloc est analysé entier, `require_main` désactivé, et le marqueur
` ```axle,fragment ` est la seule exemption.

- **Où** `crates/6-tools/axle_cli/tests/integration/doc_blocks.rs`,
  `crates/6-tools/axle_cli/tests/integration.rs`.
- **Ce qui bloque** : (1) déclarer `mod doc_blocks;` ; (2) le faire passer sur
  `docs/src/` — les fragments à marquer `,fragment`, les blocs faux à corriger ;
  (3) committer le fichier avec sa déclaration. La convention « fragment ou
  `main` synthétique » n'est plus à choisir.
- **Garde** : le test lui-même une fois déclaré ; un bloc volontairement cassé
  doit le faire tomber (à vérifier avant commit, pas encore fait).

Le cas d'école : le chantier HTTP a réécrit deux exemples de
`docs/src/concurrency/` vers `HttpRequest` / `setTimeoutMillis` /
`client.send(req)` — des formes que le CHANGELOG déclarait mortes sous
**Breaking** — et a ajouté qu'une URL `https://` lève, sous un bloc qui en
récupère trois. Les quatre exemples sont corrigés ; rien ne tient la correction.

`web/apps/docs/src/content/prose/` n'est pas concerné : c'est un artefact que
`web/tools/gen-docs.mjs` régénère depuis `docs/src` au `prebuild`.
