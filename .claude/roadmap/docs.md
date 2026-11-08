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
- **Formes documentées qui ne parsent pas, et contradiction sur le tier `Shared`** :
  `.claude/docs/memory/ownership/transitions.md:17-26` écrit `let buf : own Buffer`
  et `Nullable<own T>` ; aucune branche de `parse_type` ne consomme `Token::Own`
  (il n'est accepté qu'en préfixe de paramètre et en qualificatif de champ, §476).
  La surface réelle d'un local possédé est `Buffer` (un local est possédé), et une
  absence est `T | null`, jamais `Nullable<T>`.
  `.claude/docs/memory/memory.md:118` affirme qu'un slot `Shared<T>` suffit à choisir
  le tier partagé, alors que `docs/src/memory/shared.md:164-173` et **E0034** disent
  que c'est `share new T(…)` qui compte (`let p : Shared<Cell> = new Cell()` est
  refusé).
  - **Où** : `.claude/docs/memory/ownership/transitions.md`, `.claude/docs/memory/memory.md`.
  - **Ce qui bloque** : réécrire les deux pages ; `axle_doccheck` vérifie les liens et
    les chemins, pas la sémantique des exemples.
  - **Garde** : aucune ; un `compile_pass` sur la forme correcte et un `compile_fail`
    sur `let x : own T` fixeraient la surface.

### §514 — Des règles du langage que la doc n'écrit pas

Quatre règles que le code applique et qu'aucune page ne dit, relevées par les revues de novembre :

- **`mut` n'est pas exclusif** : deux paramètres `mut` peuvent désigner le même objet
  (`f(c, c)` compile et s'exécute). Le compilateur ne s'appuie pas sur leur absence (`noalias` n'est
  émis que pour un `own` seul), donc pas de miscompilation ; mais un lecteur venu de Rust croit à un
  `&mut` exclusif. La page doit dire « `mut` = accès en écriture, pas exclusivité », et les docs
  internes parler de `MutBorrow` plutôt que de « mutable borrow ».
- **L'ordre de sortie de portée** est décrit par paragraphes dispersés
  (`docs/src/errors/error-handling.md`, `docs/src/memory/memory.md`) : `defer` d'abord, puis `finally`, le
  destructeur après le `defer` écrit sous la déclaration, le destructeur d'arène au rewind. Un seul
  tableau d'ordre (LIFO sur tous les enregistrements) manque.
- **L'analyse d'atomicité ne lit pas les globales** : aujourd'hui inatteignable (aucun global
  mutable n'existe, un `static` est une constante, `E0720`), donc une hypothèse latente et non un
  piège. À inscrire dans `reference.md` avec son déclencheur : le jour où un global mutable existe,
  l'analyse doit le lire (voir `§38`).
- **`E0504` sur `own self` appelé à travers un `Shared<T>`** : le message doit dire la séquence
  exécutable (`let u = unshare c; if (u != null) { u.consume(); }`).

**Garde** : `axle_doccheck` pour les liens ; un `compile_fail` qui fixe le texte de `E0504`.

**Où** : `docs/src/language/tour.md`, `docs/src/memory/`, `.claude/docs/memory/philosophy.md`,
`.claude/roadmap/reference.md`.
**Taille** : S.
