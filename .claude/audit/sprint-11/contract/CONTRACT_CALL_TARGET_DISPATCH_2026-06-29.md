# Contrat sema↔codegen — Call target

**Date:** 2026-06-29
**Lens:** CONTRACT for CALL TARGET (`HirCallTarget`). Sema résout chaque
appel à un variant de `HirCallTarget` ; le dispatcher d'appel de codegen
doit abaisser (lower) *chaque* variant. On audite : (1) que l'enum
`HirCallTarget` est abaissé exhaustivement (aucun fallthrough silencieux),
(2) que l'ABI receveur/`self` correspond (statique = pas de `self`
synthétique, CONV-012), (3) que la dispatch virtuelle lit le slot de
vtable résolu par sema plutôt que de le recalculer. Audit de
consolidation : lecture seule, aucune édition de code, aucune
modification du contrat de test.

---

## Résumé

Le contrat `HirCallTarget` est **solide sur l'axe exhaustivité** : codegen
ne contient que **deux** sites `match &…target` (le dispatcher
`expr/calls.rs::lower_call` et l'unpacker `concurrency/spawn.rs`), tous
deux **sans bras `_` wildcard** et tous deux listés dans la whitelist
CONV-002. La grep `_ =>`/`.. =>` sur `HirCallTarget` dans tout
`axle_codegen/src` renvoie **zéro** résultat : ajouter un variant casse la
compilation de chaque consommateur, comme exigé (CONV-003, dispatch.md
§Exhaustiveness). La dispatch virtuelle (`TraitMethod`) lit bien
`program.trait_vtables` (table stampée par sema) sans la recalculer
(CONV-001), avec un bras `default` qui **abort proprement** via
`axle_panic_msg` plutôt que `unreachable` (pas d'UB silencieuse).

Les points de friction se concentrent sur **un seul variant** —
`HirCallTarget::Import` — et sur **la dualité instance/statique** du
variant `Method` :

- **S2** : le traitement d'`Import` présente un **drift contrat à 3 voix**
  (gate_violations.rs vs unsupported_features.rs vs ast-to-hir-contract.md),
  et `Import` est le **seul** variant qui peut atteindre codegen et échouer
  **sans diagnostic spanné en amont** (codegen émet un
  `CodegenError::Unsupported` sans `Span` source).
- **S3** : `HirCallTarget::Method` est **dual-purpose** (méthode instance
  avec `self` prepended vs `static fn` sans `self`) ; codegen transcrit la
  forme d'arguments à l'aveugle (`resolve_method_with_id` ne valide pas
  l'arité), la décision de prepend reposant uniquement sur sema gardée par
  un watchdog grep-level (`check_static_fn_dispatch.sh`). Canal de drift
  ABI.
- **S4** : `TraitMethod` poll l'unwind inconditionnellement (ignore le
  skip `may_throw` dont bénéficient `Function`/`Method`) ; commentaire
  codegen `Constructor` trompeur sur le producteur réel.

Aucun **S1 actif** (miscompile/ABI/mémoire) confirmé : la dispatch
virtuelle, l'ABI receveur, le skip `may_throw` et le routage allocation des
constructeurs sont cohérents. Le risque S1 latent est porté par le canal
de drift S3 (Method dual-purpose) si la logique de prepend de sema
régressait sans que le watchdog grep ne l'attrape.

---

## Matrice de couverture

8 variants de `HirCallTarget` → constructeur sema → lowerer codegen →
forme ABI. (`SuperCall` est listé séparément : ce n'est **pas** un
variant de `HirCallTarget`.)

| Variant | Constructeur sema | Lowerer codegen | Forme ABI / receveur | Exhaustif ? |
|---|---|---|---|---|
| `Function(FunctionId)` | `calls/free_function.rs` (`build_function_call`, `resolve_identifier_target`), `calls/method.rs::try_impl_self_method` (trait `impl Self` → static `Function`) | `expr/calls.rs:35` arm `Function` → redirect intrinsèque (`f.intrinsic`) sinon `resolve_function` + `lower_llvm_call` | args utilisateur, **pas de self** ; skip `may_throw` via `Some(id)` ; `tail` qualifier via `effect.tail_position` | ✅ |
| `Method { class, method }` | `calls/method.rs::method_call` (instance : `self` prepended args[0]) + `static_method_call`/`method_call` (static : **pas** de self) | `expr/calls.rs:59` arm `Method` → `resolve_method_with_id` + `lower_llvm_call` | **instance** : args[0]=self ptr ; **static** : args utilisateur seuls ; skip `may_throw` via fid résolu | ✅ |
| `TraitMethod { trait_id, method_index }` | `calls/trait_dispatch.rs::trait_method_call` (receveur=args[0], résolution dans la clôture `extends`) | `expr/calls.rs:70` → `expr/trait_dispatch.rs::lower` (RTTI : load `__type_id` i32 @offset 0, `switch` par `TypeId.0`, `FunctionId` lu de `trait_vtables`) | receveur = ptr objet nu args[0] (pas de fat ptr), args utilisateur suivent ; **poll unwind inconditionnel** | ✅ |
| `Builtin(BuiltinId)` | `free_function.rs` (cascade `resolve_callable`), `method.rs::static_identifier_call` (classes builtin `Console`…) | `expr/calls.rs:55` → `builtins/mod.rs::lower_builtin_call` → `classify` par **nom** (`name_for`) → per-builtin (print/abs/bits/hash/strings) | variadique typé (`axle_printf_*`) ou intrinsèque LLVM ; pas de poll (ne throw pas) | ✅ (match sur enum `Builtin` interne) |
| `VectorBuiltin { shape, op }` | `calls/vector_builtins/*` (`try_vector_method`, `try_vector_construct`, `dispatch_vec_instance`) | `expr/calls.rs:56` → `vector_builtins/mod.rs::lower` → match exhaustif sur 14 `VectorOp` | valeurs SSA vectorielles `<NxT>` ; `_result_ty`/`_expr_id` inutilisés (re-dérivés de shape+op) | ✅ (14 `VectorOp`, sans wildcard) |
| `Constructor(TypeId)` | `stdlib_class/instantiate/body_subst.rs:405` + `body_remap.rs:278` (remap template→instance). **Aucun** site direct user-facing dans `expr/dispatch/` | `expr/calls.rs:74` → `allocation::heap_alloc` (toujours heap) | alloc + `ctor(self, args)` ; unwind propre via `call_site_unwind_cleanups` (cf. `may_throw.rs:275`) | ✅ |
| `Lambda(LocalId)` | `free_function.rs` (accepté par sema, jamais émis aujourd'hui) | `expr/calls.rs:96` → `internal_err(LAMBDA_LEAKED_PAST_SEMA)` | rejeté ; gardé par E0700 (`unsupported_features.rs:76`) | ✅ |
| `Import(ImportId)` | `free_function.rs:121` (`CallableResolution::OpaqueImport`, id sentinelle 0) | `expr/calls.rs:97` → `unsupported(call_target_not_implemented(discriminant))` | rejeté ; **NON gardé par sema** (différé, cf. `unsupported_features.rs:88-107`) | ✅ |
| — `SuperCall` (HirStmtKind, **pas** un HirCallTarget) | `stmt::misc::super_call` (stampe `base_class`/`base_ctor`) | `expr/super_call.rs::lower_super_call` → `Base::__ctor(self, args…)` | `self` (param[0] de la fn englobante) prepended via `lower_args_prepended` ; contourne entièrement le dispatcher `HirCallTarget` | n/a (stmt dispatcher) |

Consommateurs **secondaires** de `HirCallTarget` (hors dispatch
principal), tous vérifiés sans wildcard fautif :

- `concurrency/spawn.rs:148-167` — unpacker (whitelist CONV-002) : match
  exhaustif, 6 variants groupés rejetés via `internal_err`
  (`SPAWN_TARGET_NOT_DIRECT_LEAKED_PAST_SEMA`), miroir de l'E0710..E0713 de
  sema (`unsupported_features.rs::check_spawn_target`).
- `ctx/resolve.rs` — n'utilise `HirCallTarget` qu'en commentaire ;
  `resolve_function`/`resolve_method` sont génériques (pas de match kind).
- côté sema : `may_throw.rs`, `exception_check.rs`, `ffi_string_ownership.rs`,
  `call_effects.rs`, `tail_call.rs`, `inline_decision.rs` consomment l'enum ;
  vérification de cohérence laissée aux audits dédiés à ces passes.

---

## Findings

### S2-1 — Drift contrat à 3 voix autour de `HirCallTarget::Import`

Trois sources décrivent le sort d'un `Import` qui atteint codegen, et
elles **se contredisent** :

1. `crates/axle_codegen/src/error/msg/gate_violations.rs:26` —
   `IMPORT_CALL_LEAKED_PAST_SEMA` = *« HirCallTarget::Import reached
   codegen — sema's checks::unsupported_features should have rejected with
   E0702 »*. Implique : atteindre codegen = bug sema (devrait avoir été
   rejeté en E0702).
2. `crates/axle_sema/src/hir_checks/unsupported_features.rs:88-107` — le
   commentaire dit explicitement que sema **ne rejette PAS** `Import`
   (différé : *« rejecting here would break the use-then-link
   workflow »*), et annonce que codegen *« surfaces a focused internal
   error (`IMPORT_CALL_LEAKED_PAST_SEMA`) »*.
3. `.claude/docs/sema/lowering/ast-to-hir-contract.md:11` — *« 
   HirCallTarget::Import deliberately reach codegen and surface a focused
   codegen Internal leak marker »*.

**La réalité du code** (`crates/axle_codegen/src/hir_codegen/expr/calls.rs:97`) :

```rust
HirCallTarget::Import(_) => Err(unsupported(msg::call_target_not_implemented(
    std::mem::discriminant(target),
))),
```

→ c'est un `CodegenError::Unsupported`, **ni** un `internal_err`, **ni** via
`IMPORT_CALL_LEAKED_PAST_SEMA`. Conséquences :

- La constante `IMPORT_CALL_LEAKED_PAST_SEMA` est **définie mais jamais
  utilisée** sur le chemin d'appel (grep : seule autre occurrence = le
  commentaire sema qui s'y réfère). C'est de la dette de contrat : le doc
  pointe une constante morte.
- Le texte E0702 de la constante est **faux par construction** : E0702
  n'est jamais émis pour `Import` (sema le laisse passer à dessein). Si un
  jour un dev branche cette constante en croyant « réparer un leak », il
  introduira un `internal_err` sur un chemin que sema considère légitime.

Sévérité S2 (contract-hole) car les trois sources de vérité divergent sur
le **seul** variant à comportement inter-couche non trivial.

**Reco (consolidation doc, pas code)** : aligner les trois énoncés sur le
comportement réel — *« `Import` n'est pas gardé par sema (différé) ; s'il
atteint codegen, il devient un `CodegenError::Unsupported`
(`call_target_not_implemented`), capté par
`check_unsupported_in_codegen.sh` »* — et marquer
`IMPORT_CALL_LEAKED_PAST_SEMA` comme à retirer (ou à brancher) selon la
décision retenue.

### S2-2 — `Import` peut atteindre codegen sans diagnostic spanné (à confirmer reachability)

Chaîne : `calls/free_function.rs::resolve_identifier_target` →
`ctx.resolve_callable(name)` (`hir_builder/ctx/callable.rs:67`) renvoie
`CallableResolution::OpaqueImport` quand `lookup_import(name)` réussit mais
que l'alias `orig` ne résout vers **aucune** fn / builtin / méthode stdlib.
Ce cas devient `HirCallTarget::Import(ImportId::new(0))`. Sema **ne le
diagnostique pas** (`unsupported_features.rs:88-107`, choix délibéré). Il
atteint donc codegen → `CodegenError::Unsupported` **sans `Span` source**.

Cela contredit la garantie 5 de `ast-to-hir-contract.md` (*« Unlowered
shapes are rejected at sema time, with a span »*) et la règle diagnostic
« toujours montrer la source ». Le `CodegenError::Unsupported` est compté
par `check_unsupported_in_codegen.sh` mais ne porte pas la localisation
source que porterait un `E0xxx` sema.

`(à confirmer)` : la *reachability* dépend de la capacité d'un programme
utilisateur à enregistrer un alias d'import non résoluble aujourd'hui (les
imports n'étant pas implémentés). Si `lookup_import` ne peut être peuplé
que par des chemins stdlib contrôlés, l'exposition utilisateur est nulle et
le finding retombe en S3 (dette). Si un `use lib::foo;` utilisateur peut
peupler la table d'alias, c'est un trou de contrat S2 réel (message sans
span pour du code utilisateur).

### S3-1 — `HirCallTarget::Method` dual-purpose : codegen transcrit l'arité à l'aveugle

`Method { class, method }` sert **deux** ABI distinctes :

- **instance** : sema préfixe le receveur en args[0]
  (`method.rs:175-179` : `std::iter::once(receiver).chain(user_hir_args)`).
- **static** (`static fn` dans un corps de classe) : sema **ne préfixe
  pas** (`method.rs:175` branche `is_static` → `user_hir_args` seuls ;
  idem `static_method_call:395`).

Le **même** variant cible porte les deux formes ; la distinction vit
uniquement dans la décision de prepend de sema, pilotée par
`f.kind.is_static_method()`. Côté codegen, `expr/calls.rs:59-66` appelle
`resolve_method_with_id(class, method)` puis `lower_llvm_call` avec
`args` **tels quels** : `resolve_method_with_id` (`ctx/resolve.rs:98-119`)
ne valide **pas** l'arité contre la signature LLVM — il renvoie juste
`(fn_val, fid)`. `args::lower_args` abaisse ce qu'on lui donne.

Donc : si la logique de prepend de sema régressait (ex. un `self`
synthétique injecté sur le chemin static, ou un receveur oublié sur le
chemin instance), codegen émettrait un `build_call` avec un nombre
d'arguments **incohérent** avec la signature → échec du vérificateur LLVM
au mieux, **miscompile/ABI mismatch** au pire. Le seul garde-fou est
`tools/check_static_fn_dispatch.sh`, un check **grep-level structurel**
(il cherche `insert(0, … This …)` gardé par `is_static` dans
`hir_builder/expr/`), pas une vérification sémantique d'arité.

Sévérité S3 (canal de drift) : pas de bug actif observé (le chemin est
correct aujourd'hui), mais le contrat repose sur une convention non
vérifiée côté codegen. Une assertion défensive *« arité args == arité
signature LLVM »* dans `lower_llvm_call` (renvoyée en `internal_err`)
transformerait ce drift latent en échec typé et fort.

`(à confirmer)` : opportunité de faire porter au HIR un fait explicite
(`Method { …, has_self: bool }` ou un variant `StaticMethod` distinct) pour
que l'exhaustivité Rust force codegen à traiter les deux formes — au lieu
de dépendre d'une forme d'arguments implicite. C'est un choix d'archi
(remonter le fait en sema), à arbitrer hors consolidation.

### S3-2 — Producteur réel de `Constructor` divergent du commentaire codegen

`expr/calls.rs:80-88` commente : *« user wrote bare `Foo(args)` as an
expression and escape analysis found no stack candidate »*. Or la grep des
sites de **construction** de `HirCallTarget::Constructor` ne trouve, hors
tests, que :

- `stdlib_class/instantiate/body_subst.rs:405` et `body_remap.rs:278` —
  remapping template→instance lors de l'instanciation générique stdlib.

Aucun site dans `hir_builder/expr/dispatch/` n'émet `Call(Constructor)`
pour un `Foo(args)` utilisateur : `new Foo()` lowerise vers
`HirExprKind::{Heap,Stack,Arena,Shared}Alloc`, pas vers
`Call(Constructor)`. Le commentaire décrit donc un producteur qui ne
semble pas exister sur le chemin user-facing courant. Sévérité S3 (doc
in-code trompeuse, CONV-029/031) — utile de réaligner le commentaire sur
le producteur effectif (substitution de template stdlib) et de confirmer
que le bras codegen `Constructor` est bien atteignable par ce seul chemin.

### S4-1 — `TraitMethod` poll l'unwind inconditionnellement

`expr/trait_dispatch.rs:146` appelle
`exceptions::emit_post_call_unwind_check(cg, Some(expr_id))` **toujours**,
sur le bloc merge. Les chemins `Function`/`Method` (`calls.rs:148-154`)
bénéficient du skip `may_throw` (`skip_check = !cg.callee_may_throw(id)`).
La dispatch trait ne consulte pas `may_throw` des corps concrets : même
quand sema a prouvé qu'aucun implémenteur ne throw, le poll est émis. Coût
perf uniquement (un load+branch mort), pas de correction. S4. Une
amélioration consisterait à OR-er le `may_throw` sur l'ensemble des
`FunctionId` du `switch` et à skipper si tous sont prouvés non-throwing.

### S4-2 — `VectorBuiltin` : paramètres `_result_ty`/`_expr_id` inertes

`vector_builtins/mod.rs::lower:77-78` reçoit `_result_ty`/`_expr_id`
« pour parité avec les autres bras `HirCallTarget` » mais les ignore (type
résultat re-dérivé de `shape`+`op`). Conséquence bénigne attendue : pas de
poll post-appel (les ops vectorielles ne throw pas — correct), pas de
câblage `expr_id` vers les cleanups d'unwind (correct, pas d'alloc). Noté
pour complétude de la matrice ; aucune action requise.

---

## Canaux de drift

| # | Fait stampé par sema | Lu par codegen | Risque si divergence | Garde-fou actuel |
|---|---|---|---|---|
| D1 | Décision prepend `self` (instance vs static) via `is_static_method()` (`method.rs:165-179`) | `calls.rs:59` passe `args` à l'aveugle ; `resolve_method_with_id` ne valide pas l'arité | **ABI/arg-count mismatch → miscompile** (S1 latent) | `check_static_fn_dispatch.sh` (grep structurel, **pas** sémantique) ; exhaustivité Rust **n'aide pas** (même variant) |
| D2 | `trait_vtables[(trait,class)][method_index]` (`hir_analyses::trait_vtables`) | `trait_dispatch.rs::implementor_rows` lit la table, ne recalcule pas (CONV-001 ✅) | table vide / dérivée du set de classes vivant | `internal_err(TRAIT_DISPATCH_NO_IMPLEMENTORS)` + bras `default` → `axle_panic_msg` (pas d'UB) ✅ |
| D3 | `__type_id` i32 @ offset 0 (garanti par E0609 : throwable ne peut implémenter un trait) | `trait_dispatch.rs:71-76` load i32 @ offset 0 sans re-vérifier la forme objet | tag décalé (header exception) → mauvaise sélection de corps | E0609 (`trait_conformance`) ; guard ptr `RECEIVER_NOT_PTR` ✅ |
| D4 | `effect` (`call_effects`, `tail_position`, `preserves_caller_locals`), `f.intrinsic`, `callee_may_throw` | `calls.rs:31,41,120,148` lisent les champs (CONV-001 ✅) | cache local stale / tail invalide / poll manquant | champs HIR lus directement, pas de miroir EmitState ✅ |
| D5 | Gating Lambda=E0700, spawn=E0710..E0713 (sema) ; **Import non gardé** | `calls.rs` `internal_err` (Lambda) / `unsupported` (Import) ; `spawn.rs` `internal_err` | Import : message sans span pour code user (S2-2) ; Lambda : cohérent | `check_unsupported_in_codegen.sh` (cap, pas span) |
| D6 | `Constructor` → unwind via `call_site_unwind_cleanups` (drop_insertion) ; `may_throw.rs:275` traite Constructor comme call | `calls.rs:89` → `allocation::heap_alloc(…, expr_id)` (poll propre) | ctor throwing sans cleanup | `expr_id` fil conducteur vers cleanups ✅ |

Le **canal le plus chaud est D1** : c'est le seul où un drift produirait un
miscompile/ABI sans qu'aucune exhaustivité Rust ni aucun check sémantique
ne l'attrape (seul un grep structurel veille). Les D2/D3/D6 sont bien
défendus par des `internal_err` et des gates sema.

---

## Synthèse priorisée

| Prio | ID | Sévérité | Sujet | Action de consolidation (doc/observation, pas code) |
|---|---|---|---|---|
| 1 | S3-1 / D1 | S3 (S1 latent) | `Method` dual-purpose, arité non validée côté codegen | Documenter le contrat « sema décide le prepend self, codegen transcrit sans valider » ; proposer (archi) une assertion d'arité dans `lower_llvm_call` ou un fait HIR explicite `has_self`/variant `StaticMethod` |
| 2 | S2-1 | S2 | Drift contrat 3-voix sur `Import` (gate_violations vs unsupported_features vs ast-to-hir-contract) | Aligner les 3 textes sur la réalité (`CodegenError::Unsupported` via `call_target_not_implemented`) ; statuer sur `IMPORT_CALL_LEAKED_PAST_SEMA` (const morte) |
| 3 | S2-2 | S2 (à confirmer) | `Import` atteint codegen sans diagnostic spanné | Confirmer la reachability user de `OpaqueImport` ; si atteignable, contrat-hole (message sans span) à reclasser ; sinon S3 dette |
| 4 | S3-2 | S3 | Commentaire `Constructor` (calls.rs:80-88) décrit un producteur user inexistant | Réaligner le commentaire sur le vrai producteur (substitution template stdlib `body_subst.rs`) |
| 5 | S4-1 | S4 | `TraitMethod` poll unwind inconditionnel (pas de skip `may_throw`) | Noter l'opportunité perf (OR des `may_throw` sur les `FunctionId` du switch) |
| 6 | S4-2 | S4 | `VectorBuiltin` params `_result_ty`/`_expr_id` inertes | Aucune action (documenté, comportement correct) |

**Points sains confirmés** (à ne pas régresser) : exhaustivité totale du
dispatcher `HirCallTarget` (2 sites, 0 wildcard, grep `_ =>` vide) ;
dispatch virtuelle lisant `trait_vtables` sans recalcul (CONV-001) ; bras
`default` du switch trait abortant proprement (pas d'`unreachable` UB) ;
ABI receveur trait = ptr nu sans fat pointer ; skip `may_throw` correct
sur `Function`/`Method` ; `SuperCall` correctement isolé comme statement
hors du dispatcher d'appel.
