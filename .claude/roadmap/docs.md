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

### §657 — Commentaires signalés douteux par la passe d'unification, non vérifiés 🟡

La passe sur les commentaires de la branche n'a rien modifié sur un simple
soupçon : chaque ligne ci-dessous est un commentaire qu'un relecteur a signalé et
que personne n'a encore comparé au code. Un chemin court peut être une
ré-exportation valide ; un nom introuvable peut être celui d'un mécanisme disparu,
et la phrase autour est alors fausse au-delà du nom.

**Noms de fonctions ou de modules qui n'existent pas**

| Nom cité | Où | Ce qui existe |
|---|---|---|
| `invoke_ctor`, `lower_alloc` | neuf commentaires : `hir_builder/expr/mem/ctor_check.rs`, `stdlib_class/ctor_shape.rs`, `handle_verdict.rs`, `register.rs`, `trait_box/synth.rs`, et `axle_codegen/.../alloc/tests.rs` | `resolve_ctor` et `call_ctor` dans `alloc/heap.rs` ; à vérifier : codegen marche-t-il encore la chaîne de bases ? |
| `synthesize_destructors` | `synth_dtor/field_cleanup.rs`, `pipeline/exports.rs` | `synth_dtor::run` |
| `renumber_in_place`, `rewrite_params_in_place` | `hir_passes/dispatch/inline_trivial/mod.rs`, `axle_hir/src/expr/predicates.rs` | rien de ce nom |
| `callee_ownership` | doc de `collect_moved_out`, `drop_insertion/bindings/moved_out.rs` | rien de ce nom |
| `entries_to_emit` | doc de `mark_release_order`, `drop_insertion/ledger/release_order.rs` | rien de ce nom |
| `super::consume` | doc de module de `hir_checks/ownership/flow/mod.rs` (E0501) | rien de ce nom |
| `close_fields` | un commentaire de test de `axle_sema_kernel/src/relational/summary.rs`, `axle_sema/tests/relational_invariant.rs` | rien de ce nom |
| `Machine::write_to_file` | doc de module de `axle_codegen/src/binary/object/machine.rs` | rien de ce nom |
| `link_in_module` | deux docs de `axle_codegen/src/compiler/mod.rs` | peut-être `internalize_post_link` |
| `emit_null_guard(cg, ptr)` | `mem/array_alloc_guards.rs` | rien de ce nom ; peut-être une hypothèse |
| `init` (en lien) | `axle_runtime/src/simd_dispatch/mod.rs` | `__axle_simd_init` |
| `runtime_meta` | doc de `transitive_extends`, `axle_stdlib/build_modules/metadata.rs` | `runtime_metadata()`, `RUNTIME_METADATA` |
| `mem::block_cache` | doc de `frame_pool`, `axle_runtime/src/lib.rs` | `block_cache` à la racine du crate |
| une mutabilité `Const` | quatre commentaires de `hir_builder/scope.rs` | `Mutability::{Mutable, Immutable}` |

**Chemins courts à confirmer** (peut-être des ré-exportations)

| Chemin cité | Où | Emplacement du fichier |
|---|---|---|
| `hir_passes::string_acquire` | `synth_dtor/owned_string_fields.rs`, `axle_codegen/.../builtins/string_clone.rs` | `hir_passes/memory/string_acquire` |
| `hir_passes::payload_binder_move` | `hir_checks/ownership/flow/transfers.rs` | `hir_passes/memory/payload_binder_move.rs` |
| `crate::hir_codegen::functions::bind_params` | `axle_codegen/.../read/function.rs` | la fonction est `bind_parameters`, dans un module privé |
| `crate::hir_codegen::mem::array_size` comme lecteur du plafond | doc de `proven_count_ceiling`, `read/program.rs` | le lecteur serait `mem::new_array` |

**Phrases dont le sens est en doute**

| Phrase | Où | Le doute |
|---|---|---|
| la garde de `?.` est posée « par une passe ultérieure » | doc de module de `hir_builder/expr/access_grp/access.rs` | la doc de `safe_field_access`, même fichier, dit codegen ou `safe_nav::guard_null` sur place |
| remplissage « zéro / `false` / `null` » | `parse_typed_array_constructor`, `axle_parser/src/expressions/prefix.rs` | chaîne vide pour `string` et `'\0'` pour `char`, d'après un relecteur |
| la doc décrit une fonction qui « répond `false` en silence » | sur `enum Adoption`, `hir_builder/expr/thin_fn.rs` | elle semble appartenir à `adopt_thin_fn_type`, qui n'a pas de doc |
| « n'émet aucun flot de contrôle » | doc de module de `axle_codegen/.../expr/match_pattern.rs` | `match_or` construit ses blocs |
| l'édition de liens est « un sous-processus » | doc de `emit_and_link`, `binary/object/compose.rs` | elle est dans le processus sous Windows |
| la garde est « la région que l'incrément ouvre » | doc de `emit_dec_is_last`, `alloc/refcount/dec.rs` | la fonction décrémente |
| `Withheld` : « trois faits, pas un » | `drop_insertion/ledger/release/vocab.rs` | l'énumération a six variantes |
| `r == 0` | doc de `int_signed_div`, `axle_codegen_kernel/src/builder/arith.rs` | le paramètre est `rhs` |

**Contre les conventions de commentaire**

| Constat | Où |
|---|---|
| un chiffre qui a l'air mesuré : un dump `Debug` « dix fois plus long » | `pretty/hir_dump/mod.rs` |
| une narration d'historique : « how one call site got it and the other did not » | doc de `global_string_ptr`, `axle_codegen_kernel/src/builder/memory.rs` |

**Liens que rustdoc ne vérifie jamais** : les scripts de build
(`axle_runtime/build/*.rs`, `axle_stdlib/build.rs`) lient `collect_trait_throws`,
`generate_native_ir_registry`, `run_pipeline` et un module `build_modules` (avec
`::metadata`, `::native_scan`, `::native_raise`) qui n'existe pas sous ce nom.

**Garde** : `cargo doc --document-private-items` sans avertissement pour les liens ;
rien de mécanique pour les noms en simples backticks ni pour le sens.

**Taille** : S par ligne, une fois le code lu.

---

## Open items consolidated from the audits

Open findings the `.claude/audit/` and `.claude/ideas/` documents carried, verified against the
code when they were moved here. Each entry names the guard that keeps it fixed.

### §908 — Record the `===` decision in the decisions register (review D8 is superseded by §582) 🟢

REPRO: the review's D8 asks for one strict `==` and the removal of `===` with E0772. The ledger decision §582 (`.claude/roadmap/features.md:3295-3323`) keeps `==` as content equality and `===` / `!==` as identity, and lists them as delivered. E0772 is still emitted for `===` on a value (`.claude/docs/errors/codes/types-and-members.md`). The register `.claude/audit/decisions/README.md` has no row for D8.

The `@derive(Eq, Hashable)` half of D8 is delivered (`crates/1-frontend/axle_parser/src/declarations/derive/value.rs`, struct and enum): nothing open there.

**Guard**: a row in `.claude/audit/decisions/README.md` that cites §582 as the decision and marks D8 rejected; `cargo run -p axle_doccheck` green.

**Where**: `.claude/audit/decisions/README.md`; the operator table in `.claude/docs/language/expressions-and-control-flow.md` already names `===`.

**Size**: S

**Source**: `.claude/audit/decisions/2026-11-23-syntax-review-v0.23.md`, D8 (section 3.6). The ledger has no D8 entry: the decision lives only in §582.

### §923 — The perf/debug guide does not describe the introspection surface 🟡

REPRO: `grep axle_why .claude/audit/AXLE_PERF_DEBUG_GUIDE.md` returns nothing, while `--emit=decisions`, `--emit=checks`, `axle_why`, `axle_matrix`, `axle_trace` and `axle_own` exist (`.claude/docs/overview/introspection.md`, `crates/6-tools/axle_cli/src/cli_args.rs:23-51`).

**Guard**: review (`axle_doccheck` cannot decide completeness); the guide must name these tools in §1, §5 and §16.
**Where**: `.claude/audit/AXLE_PERF_DEBUG_GUIDE.md` (§1 flags, §5 HIR, §16 verification).
**Size**: S.
**Source**: `.claude/docs/overview/introspection.md`; lot 1e check.
