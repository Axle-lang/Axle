# Ronde 2, agent 08 : le modèle d'erreur d'Axle, sans la suspension

Date : 2026-12-15. Périmètre : `! E`, `throw`, `catch`, `try`/`finally`, `defer`, `never`,
constructeurs, types de fonction, conventions d'échec de la stdlib, E0001, et `!` contre
`try expr`. La suspension (`parks`) est hors sujet.

Lecture seule : `Read`, `git grep`, `grep`. Aucune commande cargo, aucune écriture dans le
dépôt. Les comptes de samples et de signatures sont des `grep`, approximatifs (marqués `~`).
Snippet cible (345 lignes, non compilé) : `/tmp/claude-1000/s/765837966066/scratchpad/round2/08/snippet.axle`.

---

## 0. Décisions

| Question | Décision | § |
|---|---|---|
| **Q11** : `catch` en forme valeur sur un appel `void` | Refusé (E0824). Le `void` passe par le bloc `try`. | 2.4 |
| **Q11** bis : valeur produite par un `catch` puis jetée en instruction | Refusé (E0824). Le bloc `try` remplace. | 2.4 |
| **Q14** : `fn() : never ! E` | Permis. `never` = ne rend pas ; `! E` = ne sort que par ces exceptions. Axes indépendants. | 2.6 |
| **Q15** : `fn(A) : R` ne porte pas `! E` | Statu quo confirmé. Le refus devient E0834 (aujourd'hui une erreur de parse anonyme). | 2.8 |
| **`!` contre `try expr`** | `!` gardé. L'argument de l'expert 03 tient sur la lecture, mais la synthèse l'arbitre avec un outil inexistant. | 3 |
| **E0001** | Garde les mismatches de type de valeur. Les autres causes vont en 14 codes nouveaux, E0823 à E0836, sans renumérotation. Champ `fix` typé, sérialisé avec `data`. | 5 |

---

## 1. État constaté

| Point | Où | Constat |
|---|---|---|
| `!` de signature | `crates/1-frontend/axle_parser/src/declarations/functions.rs` L68-72 | Lu juste après le type de retour. |
| Type de fonction | `crates/1-frontend/axle_parser/src/types/paren.rs` L40-68 | `(A) => R` consomme `R` et s'arrête. `AxleType::Function` n'a pas de champ d'erreur : un `! E` après un type de fonction n'est lu par personne, refus de parse sans nom. |
| `never` | nulle part comme type | `docs/public/errors/error-handling.md` L629-631 et L851 : « no diverging `Never` type ». |
| Chemins qui se terminent | `crates/0-base/axle_common/src/abi/runtime_fn/mod.rs` L100-106 | `NEVER_RETURNS` liste `EXIT`, `PANIC_MSG`, `PANIC_NARROW`, `PANIC_OOB`, `UNHANDLED_EXCEPTION` par symbole LLVM. Lu par `catch_expr.rs` L187-196 (`diverges()`), dont le commentaire avoue ne pas pouvoir distinguer un `void` terminal d'un `void` ordinaire. |
| `catch` valeur, handler sans valeur | `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/ctrl/catch_expr.rs` L183-196 | `catch_expr_no_value` (E0001) si le handler de type `Unit` ne diverge pas. |
| `throw new X` | `error/msg/exception.rs` L56 ; sample `compile_fail/exceptions/throw_new_rejected.axle` | Refusé (E0001 `throw_new_redundant`). |
| `?` postfixe | 8 samples `compile_fail/exceptions/question_*.axle` | Refusé au parse, message nommé. |
| Clause `catch` masquée | `error-handling.md` L430-431 | Documentée « accepted but useless ». Non refusée. |
| `finally` / `defer` | `error-handling.md` L454-563 ; `tour.md` L1519-1558 ; samples `control_flow/try_finally_*` (13), `defer_runs_before_a_finally_it_leaves` | Ordre pinné : defer, catch, finally ; `return` calculé avant `finally`. |
| `removeAt` | `crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle` L322 | `T ! IndexOutOfBoundsException`, toujours levant. Ledger `features.md` I-17 (L1454) ouvert. |
| `get`, `pop`, `set`, `HashMap.get`, `HashMap.remove` | `arraylist.axle` L222, L364, L270 ; `hashmap.axle` L454, L692 | Conformes : `T | null` pour la lecture, `bool` pour l'écriture. |
| `indexOf` | `arraylist.axle` L381-386 | Rend `i64` et `-1` pour « absent ». Cinquième signal d'échec, absent du registre. |
| `rethrow` | registre v0.23 §3.5 point 3 | Pas de mot-clé. `throw e` est retypé comme la classe de la clause (test `test_rethrow_a_rethrown_binding_is_covered_as_the_class_it_is_typed`). |
| `receipts` | `git grep receipts -- crates/ docs/` | **Zéro occurrence.** `axle check --receipts` n'existe pas. |

Ordres de grandeur (`grep`) : ~285 fichiers `compile_pass` contiennent `try {` ; ~694
lignes `catch` ; ~668 lignes portent une signature `) : … ! X` (samples) ; ~232 signatures
`!` dans `stdlib/axle` (9 dans `collections/`) ; ~172 en-têtes `EXPECT_ERROR: E0001` sur 795.

---

## 2. Spécification cible

### 2.1 Signature et jeu d'erreurs

- `fn f(…) : R ! E1, E2 { … }`. Le `!` suit le type de retour, précède le corps.
- L'ensemble est **fermé**. Un membre doit être une sous-classe d'`Exception`, sinon E0823.
- Un membre redondant (`IoFailure, NotFound` quand `NotFound` dérive d'`IoFailure`) est
  **accepté** et traité comme un ensemble (tour L1494). Refuser demanderait un code pour un
  cas sans danger. Décision assumée.
- Sans `!`, la fonction ne lève pas : tout appel levant doit être couvert (E0005).
- Un constructeur porte le même `! E`. `new X(...)` propage son ensemble comme un appel.

### 2.2 `throw`

- Forme unique : `throw X(args)` (construit et lève), ou `throw e` (relève une liaison de clause, retypée comme la classe de la clause).
- `throw new X(...)` : refusé (E0823). Le scratchpad 07 l'écrit 24 fois : erreur de rédaction (§6, incohérence 2).
- `throw` d'une valeur non exception : E0823.
- **À décider** : `throw` en expression de type `never`, pour `?? throw X(…)` (scratchpad 07 L167, L184) et les bras de `match`. Recommandation : oui, le type `never` (§2.6) le couvre sans cas spécial. Non documenté aujourd'hui, à vérifier avant d'en faire une règle.

### 2.3 Propagation et E0005

- Un appel couvert par le `!` de la fonction propage **sans marque** (`error-handling.md` L337-338, sample `propagation_needs_no_marker`).
- Appel non couvert : E0005. `?` postfixe : refus de parse (samples `question_*`).
- Pourquoi pas de marque au site : voir §3.

### 2.4 `catch` : formes, Q11, ordre des clauses

| Forme | Écriture | Type de l'expression |
|---|---|---|
| Valeur, sans type | `expr catch e => v` | type de `expr` |
| Valeur, filtrée | `expr catch e : T => v` | type de `expr` |
| Valeur, bloc | `expr catch e { …; v; }` (`;` final) | type de `expr` |
| Sortie | `catch _ { return x; }` | — |
| Instruction | `try { … } catch e : T { … } finally { … }` | `void` |

Décisions :

1. **Appel `void` en forme valeur : refusé** (E0824). Le scratchpad 07 L566 écrit exactement ce cas (`connection.shutdown() catch e => eprintln(…)`), et la synthèse ne le voit pas (§6).
2. **Appel qui rend une valeur, guardé en forme valeur, valeur jetée en instruction** : refusé (E0824). Le bloc `try` remplace.
3. **Handler qui ne rend rien et ne sort pas** : E0824 (sample `catch_handler_neither_yields_nor_exits`, numéro nouveau).
4. **Handler dont le chemin finit par un appel `never`** : accepté (`never_returning_tail_in_value_catch`, `exit(101)`). Reconnu par le type, plus par `NEVER_RETURNS`.
5. **Ordre des clauses** : première correspondance, dans l'ordre du source. Une clause dont le type est sous-type d'une clause précédente est **refusée** (E0825, nouveau ; précédent `unreachable_match_arm`). **Breaking** : un programme accepté aujourd'hui peut être refusé.
6. **Clause sans type** `catch e {` : ensemble déduit du corps du `try`. **Sans liaison** `catch {` et `catch _` : acceptées (I-18).
7. **Type non throwable** (`catch e : Port`) : E0824.

### 2.5 `try` / `catch` / `finally` / `defer`

- **`finally` gardé.** Le retirer change l'ordre, et aucune équivalence ne tient :
  - `finally` s'exécute au sortir du `try`, **après** le `catch` qui a pu courir ;
  - un `defer` du bloc englobant s'exécute à la fin de ce bloc, **après** les instructions qui suivent le `try` ;
  - un `defer` dans le corps du `try` s'exécute **avant** le `catch` (règle de bloc, `tour.md` L1532 ; même ordre que les ressources, L1557-1558).
  Samples pinnant l'ordre : `defer_runs_before_a_finally_it_leaves.axle`, `try_finally_with_defer.axle`. Réponse à la proposition 07 : non.
- Ordre : corps du `try` (defers, LIFO), puis `catch`, puis `finally`. La valeur d'un `return` est calculée avant `finally`.
- Exception levée dans `finally` : non couverte par les clauses du même `try` ; couverte par un `try` englobant ou déclarée (sample `finally_throws_unhandled`, E0005).
- `try (h : T = init) { … }` : `h` immuable (E0004) ; la ressource se ferme avant `catch` et `finally`.
- `defer` dans une boucle : par tour (`edge_defer_in_loop_via_continue`).

### 2.6 `never` (Q14)

`never` remplace la liste codée en dur pour les fonctions de l'utilisateur et de la stdlib.

| Règle | Exemple | Code |
|---|---|---|
| Le corps ne peut pas tomber en fin | `fn f() : never { if (c) { exit(1); } }` | E0833 |
| Pas de `return` avec valeur | `fn f() : never { return 1; }` | E0833 |
| `never` n'est pas une valeur | `let x : i32 = die("no");` | E0833 |
| `never ! E` permis | `fn fail() : never ! ParseFailure { throw … }` | accepté |
| Appel à `never` : chemin terminé (narrowing, affectation définie, tail de `catch`, bras de `match`) | `_ => die("…")` | accepté |
| `never` en paramètre, champ ou variable | | E0833 |
| `fn(A) : never` | type de retour | accepté |

Codegen (CONV-001) : le `noreturn` LLVM vient de la signature stampée par `sema`, pas de la
table. `panicMsg` devient `extern "C" fn panicMsg(msg : string) : never;`. Les aborts implicites
de runtime (`PANIC_NARROW`, `PANIC_OOB`, `UNHANDLED_EXCEPTION`) ne sont pas déclarés en `.axle` :
leur entrée reste. La table se réduit, elle ne disparaît pas (§6, incohérence 3).

**Q14** : `fn() : never ! E` est permis. Le scratchpad 06 L537 l'écrit (`fn fail(self, detail : string) : never ! SyntaxError`) et le besoin est réel.

### 2.7 Constructeurs

- `constructor(...) ! E` : le corps et chaque `super(...)` couvrent ou déclarent leur ensemble (`s08_super_ctor_throw_unhandled`, E0005).
- `new X(args) catch e => v` : `v` est un `X` ; le handler sort ou rend un `X`, sinon E0824.
- Un constructeur qui lève après une écriture partielle libère ce qu'il a construit (samples `ctor_raises_*`). Sémantique de libération, pas de syntaxe.

### 2.8 Type de fonction (Q15)

**Statu quo confirmé : `fn(A) : R` ne porte pas de jeu d'erreurs.** `failure-transport.md`
L105-107 exclut « a first-class value — a dispatch row, a spawn target, a lifted lambda » de la
signature transportée, parce qu'elle passe par l'ABI fat-pointer, sans emplacement pour le
jeu. Ce que la synthèse appelle statu quo (« on rend `R | null` ») n'est pas dans ce passage :
c'est un contournement. Le statu quo réel est une erreur de parse anonyme (§1).

Décision : `(A) => R ! E` est refusé, E0834, avec un nom. Une valeur se construit par
enrobage : `(p : string) => readFile(p) catch e => ""`. Affecter une fonction faillible à un
type de fonction sans enrobage est aussi E0834 (`let h : (string) => string = readFile;`).
Réouverture possible quand l'ABI des valeurs de fonction portera un emplacement
(`failure-transport.md`, open decisions 1 et 3).

### 2.9 Conventions d'échec de la stdlib (registre §3.5, D13)

| Nature | Forme | Où | État |
|---|---|---|---|
| Lecture ou recherche vide | `T | null` | `get`, `pop`, `HashMap.get` | fait |
| Retrait par indice | `T | null` | `removeAt` | **ouvert** (I-17), `arraylist.axle` L322 lève encore |
| Écriture qui peut échouer | `bool` | `set`, `HashMap.remove` | fait |
| Recherche absente | `i64 | null` | `indexOf` rend `-1` | **nouveau**, absent du registre |
| Environnement (I/O, parse, réseau, délai) | `! E` | ~232 signatures | conforme |
| Indice invalide sur `a[i]` | abort | `a[i]` | conforme, non rattrapable |

1. Finir I-17 : `removeAt(i) : T | null`. C'est le seul point où la stdlib mélange trois modes.
2. `indexOf` : `i64 | null`. Changement d'API publique : `Changed` au CHANGELOG.
3. Pas de quatrième mode : la sentinelle `-1` est une cinquième convention.

---

---

## 3. `!` contre `try expr` : verdict

**`!` tient. Mais l'argument de la synthèse repose sur `axle check --receipts`, qui n'existe pas. Il faut le refaire.**

### 3.1 L'argument de l'expert 03

« `try expr` marque le site de la faille ; une relecture localise l'échec sans ouvrir la signature. Coût : un mot de plus sur chaque appel faillible. » C'est un argument de lecture sérieux.

### 3.2 Les chiffres du registre

Le seul coût chiffré est `removeAt` (registre §3.5, exemple L654-659) : un bloc `try` par retrait.
D13 / I-17 le supprime : `removeAt` rend `T | null`, `a[i]` aborte. Restent les
environnements (I/O, parse, réseau, délai) : ~232 signatures stdlib, ~668 lignes de samples.
Le nombre d'**appels** fallibles n'est pas mesuré (compilation interdite) ; c'est le chiffre
à obtenir avant toute migration.

### 3.3 Quatre raisons qui tiennent

1. **Double encodage.** `E0005` prouve déjà qu'un appel fallible est couvert. `try f()` écrit la même information une seconde fois, au site. Si l'ensemble de `f` change, le `try` reste écrit et la vérification se refait. C'est le défaut que le CLAUDE.md du projet nomme « two doors for one boundary diverge » (§7).
2. **Trois sens pour `try`.** Bloc `try { }`, ressource `try (r : T = init)`, et `try expr`. Le registre §3.5 demande déjà de documenter côte à côte les deux formes de `catch`.
3. **Le contrat public l'écrit.** `error-handling.md` L337-338 : « the call site carries **no marker** — there is nothing left for it to say ». Le registre §3.5 point 4 garde `!` pour la même raison : « the migration cost of one word for another is greater than the gain ».
4. **Le cas moteur disparaît** (§3.2).

### 3.4 Ce que la synthèse dit à tort, et la réponse

- « Le grief de greppabilité se traite par `axle check --receipts` » : **la commande n'existe pas** (zéro occurrence dans `crates/` et `docs/`). La synthèse présente un outil à venir comme acquis.
- Réponses qui existent ou se construisent :
  - **Greppabilité** : le `!` de signature suit un type de retour, avec un nom d'exception après. `!=`, `!is` et `!x` ne suivent jamais un type. Le registre §3.5 point 4 recommande l'espace autour du `!` en position de type : à confirmer dans `axle_fmt`.
  - **Lecture au site d'appel** : une indication d'éditeur qui affiche l'ensemble de l'appel. Le LSP a déjà des `inlayHints` (`crates/6-tools/axle_lsp/src/inlay_hints.rs`). Sans coût de jeton. Pas construit : fonctionnalité LSP à spécifier.
- Je concède à l'expert 03 que, sans éditeur, le site d'appel ne dit pas qu'il peut échouer. La réponse est l'indication d'éditeur, pas un mot de plus dans le code.

---

## 5. E0001 : plan de découpage

### 5.1 Causes aujourd'hui

- `crates/2-sema/axle_sema_core/src/error/msg/` : 136 fabriques `= E0001` (flow 35, types 34, internal 32, arith 12, exception 9, access 6, concurrency 3, oop 2, globals 2, bounds 1), plus quelques sites qui écrivent `ErrorCode::E0001` directement (annotation.rs).
- Samples : ~172 en-têtes `E0001`.
- Documentation publique : **une** cause documentée (`class` qui étend `Exception`, `errors.md` L263-281), pour 136 fabriques.
- `error/code.rs` L26-31 dit : « splitting it per shape would change what users observe ». C'est la raison à lever : un code est un identifiant qu'un utilisateur cite ; la forme d'un message change déjà.

### 5.2 Découpage proposé

Principe : **E0001 garde les incompatibilités de type de valeur** (son nom au catalogue : « Type mismatch »). Les autres causes vont dans des codes par famille, ajoutés à la suite de E0822. Le plus haut code alloué est E0822 (`error/code_wire.rs`). E0007, E0020, E0023 à E0025 sont retirés ou réservés : ne pas les réutiliser.

| Code | Famille | Fabriques actuelles (exemples, liste complète à dresser fabrique par fabrique) |
|---|---|---|
| **E0001** | mismatch de type de valeur (garde) | `argument_type_mismatch`, `assignment_type_mismatch`, `return_expr_type_mismatch`, `var_decl_type_mismatch`, `global_type_mismatch`, `match_arm_mismatch`, `ternary_branch_mismatch`, `array_heterogeneous`, `fixed_array_into_buffer_slot` |
| **E0823** | déclaration et `throw` d'exception | `class_extends_exception_forbidden`, `exception_extends_class_forbidden`, `exception_message_slot`, `exception_cannot_be_generic`, `throw_new_redundant`, `throw_non_exception`, `throw_not_throwable` |
| **E0824** | forme `catch` | `catch_expr_no_value`, `catch_expr_type_mismatch`, `catch_non_throwable` ; plus les cas Q11 (nouveaux) |
| **E0825** | clause `catch` inatteignable | nouveau (§2.4, 5) |
| **E0826** | exhaustivité de `match` | `match_not_exhaustive`, `match_not_exhaustive_enum`, `match_not_exhaustive_nullable` |
| **E0827** | forme de motif | `duplicate_match_arm`, `unreachable_match_arm`, `literal_pattern_kind_mismatch`, `null_pattern_on_non_nullable`, `pattern_form_unsupported`, `range_pattern_*` (3), `string_pattern_on_non_string`, `struct_pattern_type_mismatch`, `variant_pattern_*` (2), `or_pattern_binding`, `match_guard_not_bool`, `unknown_enum_variant` |
| **E0828** | valeur nullable | `field_on_nullable_receiver`, `index_on_nullable_receiver`, `method_on_nullable_receiver`, `drop_of_nullable`, `null_coalesce_*` (2), `nullable_owning_value_type` |
| **E0829** | opérande d'opérateur ou de borne | `arithmetic_non_numeric`, `arith_compound_non_numeric`, `bitwise_non_integer`, `comparison_unordered`, `equality_incompatible`, `inc_dec_non_numeric`, `invalid_compound_operator`, `logic_non_bool`, `logical_compound_target_impure`, `non_bool_condition`, `string_concat_non_string`, `ternary_cond_not_bool`, `unary_invalid_operand`, `shift_count_too_wide`, `range_bound_*` (2), `range_bounds_type_mismatch`, `vector_*` (3) |
| **E0830** | conversion et déréférencement | `invalid_cast`, `cast_unrelated_classes`, `cast_void_operand`, `cast_void_call_operand`, `downcast_without_is_proof`, `implicit_float_to_int_forbidden`, `deref_non_pointer`, `drop_not_pointer` |
| **E0831** | déclaration d'enum ou de constante | `enum_backing_not_integer`, `enum_ctor_arity`, `enum_ctor_arg_type`, `enum_discriminant_*` (2), `duplicate_enum_discriminant`, `enum_payload_unsupported`, `const_int_overflow`, `const_operand_mismatch` |
| **E0832** | indexation, membre, arité générique | `index_on_non_indexable`, `array_index_not_integer`, `array_count_not_integer`, `array_element_unsized`, `tuple_access_on_non_tuple`, `generic_*` (6), `instantiation_shape_invalid`, `non_generic_class_with_type_args`, `trait_arity_mismatch`, `trait_extends_non_trait`, `inheritance_clause_refused` |
| **E0833** | `never` | nouveau (§2.6) |
| **E0834** | jeu d'erreurs sur un type de fonction | nouveau (§2.8) |
| **E0835** | invariant interne (non atteignable par un programme) | `*_without_release_verdict`, `builtin_generic_wrapper_desync`, `callee_returns_refinement_lost`, `cleanup_local_type_missing`, `constructor_field_release_not_named`, `drop_*` (3), `enum_teardown_*` (2), `generic_method_clone_failed`, `handle_store_not_cleared`, `inferred_leaked_into_hir`, `instance_name_not_registered`, `lowering_invariant_broken`, `ownership_loop_unsettled`, `pass_schedule_invalid`, `pre_pass_missing`, `refcount_non_shared`, `reached_body_already_dropped`, `retention_unconverged`, `stdlib_metadata_*` (4), `suspension_graph_unbuildable` |
| **E0836** | forme d'appel ou de point d'entrée | `future_method_not_found`, `main_wrong_signature`, `no_main_function`, `spawn_requires_call`, `super_call_outside_method`, `thread_run_entry_not_named`, `return_value_in_void_function` |

Bilan : 14 codes (E0823 à E0836), dont 3 refus **nouveaux** (E0825, E0833, E0834). Le découpage
suit la cause, pas le fichier : un `msg/*.rs` peut contenir plusieurs familles.
`callee_returns_refinement_lost` est un invariant (E0835), pas une incompatibilité de valeur.
Les `undefined_type` et `struct_pattern_unknown_type` sont déjà E0014 : hors plan.

### 5.3 Champ `fix` lisible par machine

Aujourd'hui `SemanticError` a `hint: Option<String>` (prose) et `data: SemanticErrorData`
(faits typés). `SemanticErrorData` ne connaît que `UndefinedName` et `StdlibTypeNeedsUse`
(`crates/2-sema/axle_sema_core/src/error/diag.rs` L37-44), et le LSP ne lit `data` que pour
les quick-fix E0002 (`axle_lsp/src/code_actions/diagnostic_code.rs`).

Forme proposée, additive, sérialisée avec `serde` comme `data` :

```rust
/// A repair the diagnostic offers, in machine-readable form. The hint stays prose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fix {
    /// Byte range the edit applies to, in the file of the primary span.
    pub range: (usize, usize),
    pub edit: FixEdit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FixEdit {
    Replace { with: String },
    Insert { text: String },
    Delete,
}
```

`SemanticError` gagne `pub fix: Option<Fix>` (défaut `None`) et `with_fix(…)`, à côté de
`with_data(…)`. Le LSP lit `fix` avant le message. Vérifier que `Span` est `Serialize` ; sinon
`range` en octets, comme ci-dessus.

Cas mécaniques : `throw new X(a)` (E0823) → `Delete` du mot `new` ; `?` (parse) → `Delete`.
Pas de fix : tous les refus de type, les exhaustivités, E0833 (le choix de sortie est une
décision), E0834 (l'enrobage change le sens), E0824, `removeAt` (changement d'API).

### 5.4 Stabilité des codes et samples

1. **Ajouter, ne pas renuméroter.** E0823 à E0836 sont libres. E0007, E0020, E0023 à E0025 ne se réutilisent pas.
2. **Un commit, quatre endroits** (CONV-035) : `ErrorCode` (`code.rs`), `error_code_wire!` (`code_wire.rs`, `match` exhaustif : oubli = erreur de compilation), la ligne de `catalogue.md`, et `errors.md` pour chaque code vu d'un utilisateur.
3. `stable_id_round_trips_through_from_stable_id` (`code.rs` L509) couvre les nouveaux codes sans ajout.
4. **Le harnais est trop souple.** `crates/2-sema/axle_sema/tests/samples.rs` L26-37 accepte un échantillon dès qu'**un** code attendu est produit. Un sample `E0001` qui produit désormais `E0826` échoue (bien) ; un sample qui produit `E0001` **et** `E0826` passe en silence. Avant la migration : exiger que chaque code produit figure dans l'en-tête. Sinon le découpage ne se vérifie pas.
5. **Migration des ~172 en-têtes** : par famille, sortie du compilateur comme oracle. Réécrire l'en-tête, ne pas l'ajouter.
6. **Changement visible** : aucun programme accepté ne change de sens par le seul découpage. CHANGELOG en `Changed`. E0825 est un `Breaking` avec sa migration.
7. **E0001 se restreint** : le texte de `catalogue.md` le dit (« restreint depuis… »). Ce n'est pas une réutilisation de numéro.

---

## 6. Incohérences de `syntax-dx/SYNTHESE.md`

Trois retenues, vérifiées dans le dépôt :

1. **Synthèse §4 et R3 : `axle check --receipts` comme réponse à la greppabilité.** La commande n'existe pas (zéro occurrence dans `crates/` et `docs/`). La synthèse la présente comme acquise. Le verdict sur `!` repose en partie là-dessus (§3.4).
2. **Synthèse §8 : « programmes dans la syntaxe retenue ».** Le scratchpad 07 contient **24** `throw new` (refusés par la règle en vigueur, `error-handling.md` L311, sample `throw_new_rejected`) et un `catch e => eprintln(…)` sur un appel `void` (L566), que Q11 refuse. La synthèse ne tranche ni l'un ni l'autre : les programmes ne sont pas dans la syntaxe retenue, et la synthèse ne le signale pas.
3. **R6 : « la liste codée en dur (`exit`, `panic`, `throw`) ».** La liste réelle est `NEVER_RETURNS` (`axle_common/src/abi/runtime_fn/mod.rs` L100-106) : `EXIT`, `PANIC_MSG`, `PANIC_NARROW`, `PANIC_OOB`, `UNHANDLED_EXCEPTION`. Elle ne contient pas `throw` (terminateur de syntaxe, pas un appel), et le langage n'a pas de mot-clé `panic` (`tour.md` L1428). Le remplacement réduit la table, il ne la supprime pas (§2.6).

Mineures : Q15 (« on rend `R | null` ») n'est pas dans `failure-transport.md` L105-107, et le statu quo réel est un refus de parse anonyme ; R7 a une phrase inachevée ; `T.clamp` et `T.exact` avec `.` ne sont pas trouvés dans `tour.md` (seul `i32.from` L775), la citation « L778 » n'est pas vérifiée.

## 7. Points ouverts et risques

- **`throw` en expression `never`** (`?? throw X`, bras de `match`) : à décider (§2.2). Le scratchpad 07 l'utilise 24 fois : sans décision, sa réécriture ne sait pas quoi garder.
- **E0825** change le comportement de programmes acceptés. Le nombre de samples touchés se mesure avec le harnais, pas avec `grep`.
- **`never` en valeur** : refusé ici, pour rester compatible avec la doc. Rust l'accepte (sous-type de tout). Choix conservateur ; l'ouvrir est une décision séparée.
- **I-17 et I-18** : recommandés, non tranchés au nom du ledger.
- **Nombre d'appels fallibles** : non mesuré (§3.2). Chiffre à obtenir avant toute migration.
