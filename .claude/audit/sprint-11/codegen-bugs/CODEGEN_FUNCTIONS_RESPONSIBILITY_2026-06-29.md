# Codegen bugs — Fonctions & responsabilités

**Date:** 2026-06-29

**Lens:** Deep bug hunt + responsabilités mal placées dans l'émission de
fonctions et la construction d'appels runtime. Cibles : l'invariant
self-stripping ABI (declare strippe le `self` synthétique mais bind lie
tous les params — sûr uniquement via `should_skip_body_emission`), la
largeur de `arg_int` inférée depuis la *valeur* et non la *signature C*
(size_t vs i32 → corruption de taille d'alloc), les `into_*_value()` non
vérifiés (crash sur drift vs `internal_err`), la politique de retour
(sret/byval, promotion de `main`), la discipline de freeze, et l'ordre du
hash-seed dans le prologue de `main`. Corruption mémoire = ABI mismatch.

Périmètre lu :
`crates/axle_codegen/src/hir_codegen/functions/{mod.rs,declare.rs,emit_body.rs,main_prologue.rs,return_policy.rs,arena_reset.rs,bind_params.rs}`,
`hir_codegen/runtime/call_builder.rs`,
`hir_codegen/ctx/program_codegen.rs` (compile loop + `declare_runtime_fn`),
`hir_codegen/exit.rs`, `abi_resolver.rs`, et les sites `arg_int` dans
`alloc/{heap,transitions,free,arena_inline}.rs`. Contexte :
`.claude/docs/codegen/runtime-interface/{runtime-calls,ffi-resolver}.md`.

---

## Résumé

Le chemin d'émission de fonctions est solide sur les axes les plus
dangereux : aucun `.unwrap()`/`panic!`/`Span::dummy()` en production dans
le périmètre ; l'alignement index↔table (`mcg.functions[i]` ↔
`hir.functions[i]`) est préservé parce que la passe 2 (`declare`) ne
saute **aucune** fonction et que `should_skip_body_emission` n'agit qu'en
passe 3 (vérifié par `test_compile_skips_native_body_preserves_following_index`) ;
le freeze (`mcg.freeze()` entre passe 2 et passe 3) verrouille la table
avant toute lecture par index ; `declare_runtime_fn` détecte les
conflits de signature ; toutes les largeurs `arg_int` d'allocation sont
aujourd'hui des `i64` (`struct_size_i64`, `size_of()`, `const_int` sur
`i64_type`). L'ordre du prologue de `main` (simd → class-registry →
hash-seed → corps) place bien l'init du hash-seed avant toute
statement utilisateur.

Aucun bug **fatal en production aujourd'hui** trouvé dans ce périmètre.
En revanche **5 fragilités latentes / responsabilités dédoublées**
existent, dont une (F1) produit déjà une IR observablement incorrecte
sur fixture de test et deviendrait un miscompile en production si un
invariant sema amont se rompait. Toutes sont des **canaux de drift** :
un même fait (« main est-il promu ? », « la fn courante est-elle
main ? », « quelle est la slice ABI des params ? », « quelle largeur a
l'argument runtime ? ») est calculé à **deux ou trois endroits**, et la
sûreté repose sur une conjonction implicite inter-fichiers sans
assertion qui la verrouille.

| # | Sév. | Fichier:ligne | Nature |
|---|---|---|---|
| F1 | S2 (latent) | `return_policy.rs:23-35` vs `:53-71` | Promotion `main` calculée 2 fois, divergente |
| F2 | S3 (latent corruption ABI) | `declare.rs:84-100` + `bind_params.rs:18-33` | Strip/bind asymétrique sans assert liant le skip |
| F3 | S3 (doublon/robustesse) | `emit_body.rs:82` vs `exit.rs:177-184` | « is-main » calculé 3 fois |
| F4 | S3 (structurel) | `call_builder.rs:98-104` | Largeur runtime inférée de la valeur, pas de SSOT signature |
| F5 | S3 (latent panic) | `heap.rs:188`, `transitions.rs:84/139`, … | `into_*_value()` non vérifié → panic sur drift |

---

## Findings

### F1 — La promotion `void main → i32 main` est décidée deux fois, et les deux calculs peuvent diverger — S2 (latent miscompile)

`return_policy.rs` contient **deux** dérivations indépendantes du fait
« main a-t-il été promu en `i32` ? » :

1. `effective_return_type` (lignes 23-35) calcule un *fallback* robuste :
   ```rust
   let needs_fallback = matches!(f.effective_return_type, HirType::Unit)
       && (!matches!(f.return_type, HirType::Unit) || f.name == fn_name::MAIN);
   if needs_fallback { /* clone + promote_main_signature() → i32 */ }
   ```
   Donc même quand le champ `effective_return_type` n'a **pas** été
   stampé par `analysis::main_signature::run` (fixtures de test, ou
   dérive de pipeline), cette fonction renvoie quand même `i32` pour
   `main`. C'est ce type qui définit la **signature LLVM** de la fonction
   (lu par `declare` ligne 21).

2. `emit_default_return` (lignes 53-71) recalcule la promotion
   **uniquement depuis le champ brut**, sans le fallback :
   ```rust
   let main_promoted = matches!(f.return_type, HirType::Unit)
       && f.name == fn_name::MAIN
       && f.effective_return_type != f.return_type;   // ← champ brut
   if matches!(effective_ret, HirType::Unit) || main_promoted {
       return cg.emit_function_exit(ExitReason::Return { value: None });
   }
   cg.mcg.builder.build_unreachable()?;                 // ← sinon
   ```

**Divergence.** Quand `f.effective_return_type` est laissé à son défaut
`Unit` (champ non stampé) :
- `effective_return_type(f)` (chemin 1) → `Cow::Owned(i32)` → la
  signature LLVM de `main` est `i32`, et `emit_body:141` appelle
  `emit_default_return(.., effective_ret = i32)`.
- dans `emit_default_return`, `main_promoted = Unit==Unit && main &&
  (Unit != Unit)` = `false`, et `effective_ret = i32` n'est pas `Unit`
  → on tombe sur **`build_unreachable()`** au lieu de `ret i32 0`.

C'est **observable** : le test `mod.rs::empty_main_compiles_and_verifies`
construit `bare_fn("main", Unit)` (donc `effective_return_type = Unit`,
voir `bare_fn` lignes 47-55), corps vide → non terminé →
`emit_default_return` émet `unreachable` dans un `main` typé `i32`. Le
test passe quand même (`module.verify()` accepte `unreachable`, et
l'assert ne vérifie que `return_type.is_some()`), masquant le défaut.

**En production**, `main_signature::run` stampe `effective_return_type =
i32`, donc `f.effective_return_type (i32) != f.return_type (Unit)` →
`main_promoted = true` → `ret`/`__axle_exit(0)` correct. Le bug ne se
matérialise donc qu'en cas de **drift amont** (passe de signature non
exécutée / non stampée). Si cela arrivait, un `main` tombant en fin de
corps deviendrait `unreachable` → `ud2`/trap à la sortie du process au
lieu d'un code retour 0 — un miscompile silencieux.

**Responsabilité.** La promotion est une décision **sema** matérialisée
sur `effective_return_type` (CONV-001). `emit_default_return` ne doit pas
la re-dériver depuis le champ brut : il doit consommer le **même**
résultat que `effective_return_type(f)` (chemin 1). Deux lectures du même
fait = canal de drift.

**Fix.** Faire dépendre `emit_default_return` du seul promoteur : p.ex.
calculer `let eff = effective_return_type(f);` et tester
`matches!(eff.as_ref(), HirType::Unit)` pour la branche `ret void`, et
`f.name == fn_name::MAIN && !matches!(f.return_type, …non-Unit…)` pour la
branche promue — ou mieux, faire renvoyer à `effective_return_type` un
petit `ReturnShape { ty, is_main_promoted }` que les deux sites lisent.
Supprime la possibilité d'incohérence.

---

### F2 — Strip du `self` synthétique (declare) vs liaison de tous les params (bind) : la sûreté tient à une conjonction inter-fichiers non assertée — S3 (latent corruption ABI)

`declare.rs::abi_param_slice` (lignes 84-100) retire le `self : User(class)`
synthétique en index 0 pour les **ctors natifs de handle-class stdlib** :
```rust
let is_handle_ctor = f.is_native
    && f.name.ends_with(CTOR_METHOD_SUFFIX)
    && matches!(f.params.first(),
        Some(p) if matches!(&p.ty, HirType::User(tid)
            if cg.hir.stdlib_handle_classes.contains(tid)));
if is_handle_ctor { &f.params[1..] } else { &f.params }
```
La signature LLVM exposée a donc `N-1` params. En face,
`bind_params.rs::bind_parameters` (lignes 18-33) itère **tous** les
`f.params` (les `N`) et lie `p.id.0 → get_nth_param(i)`.

L'asymétrie n'est **sûre que parce que** la condition de strip contient
`f.is_native`, et qu'un `f.is_native` est sauté en passe 3 par
`should_skip_body_emission` (`ctx/program_codegen.rs:430-432` :
`f.is_native || f.is_template_body`). Donc pour tout cas strippé,
`emit_body` (et donc `bind_parameters`) **ne tourne jamais**.

**Le problème** : ce couplage critique est réparti sur **trois fichiers**
(`declare.rs`, `bind_params.rs`, `program_codegen.rs`) et n'est verrouillé
par **aucune assertion**. Rien n'empêche un futur changement d'élargir le
strip à une forme **non-native** (ou de faire émettre un corps à certains
natifs). Dans ce cas, `bind_parameters` désaligne en silence :
- `p[0] = self` → `get_nth_param(0)` = **premier vrai argument
  utilisateur** (le `self` ayant disparu de la signature LLVM) ;
- chaque `p[k]` suivant lie le mauvais slot ;
- le dernier index `get_nth_param(N-1)` renvoie `None` →
  `internal_err(param_index_missing(N-1))`.

Soit un **misbind partiel silencieux** (les premiers params pointent une
valeur décalée) **suivi** d'un `internal_err` tardif — la signature d'une
corruption ABI. Le `internal_err` final sauve d'un crash franc, mais les
liaisons décalées intermédiaires sont déjà fausses si jamais la branche
était partiellement consommée avant l'overflow.

**Responsabilité mal placée.** « Quels params apparaissent dans la
signature LLVM » est décidé dans `declare.rs::abi_param_slice`, mais
`bind_params.rs` réénumère indépendamment la liste complète. La slice ABI
doit être **single-source** : un seul `abi_param_slice(cg, f)` consommé
par *declare* **et** *bind*.

**Fix.** (a) Faire lire à `bind_parameters` la même slice ABI que
`declare` (extraire `abi_param_slice` dans un module partagé, l'appeler
des deux côtés) ; et/ou (b) ajouter en tête de `bind_parameters` :
```rust
debug_assert_eq!(
    llvm_fn.count_params() as usize, f.params.len(),
    "bind_parameters lie tous les f.params : la signature LLVM doit avoir \
     la même arité (le strip self est réservé aux natifs, dont le corps \
     est sauté par should_skip_body_emission)");
```
qui transforme la rupture d'invariant en échec bruyant immédiat plutôt
qu'en misbind.

---

### F3 — « la fonction courante est-elle `main` ? » est calculé de trois façons — S3 (doublon / robustesse)

Trois sources pour le même fait :

1. `emit_body.rs:82` stocke
   `current_fn_is_program_entry = f.name == fn_name::MAIN`
   (lu par `exceptions/unwind.rs:41`).
2. `exit.rs:177-184` `current_fn_is_main()` **re-dérive** via lookup :
   ```rust
   self.state.bindings.current_fn_id
       .and_then(|fid| self.hir.functions.get(fid.0 as usize))
       .map(|f| f.name == fn_name::MAIN).unwrap_or(false)
   ```
   (utilisé par `emit_valued_terminator:154` pour choisir `__axle_exit`
   vs `ret`).
3. `emit_body.rs:92` / `return_policy.rs:25,64` testent en ligne
   `f.name == fn_name::MAIN`.

Le flag (1) est posé au début du corps et est la source **autoritaire et
bon marché**. La méthode (2) refait un lookup `hir.functions[fid.0]` qui
repose sur l'invariant **FunctionId.0 == position dans `hir.functions`**
(maintenu par `HirProgram::push_function`, `program/mod.rs:302-305`, qui
écrase `f.id = FunctionId::new(len)` — CONV-027) (à confirmer que toute
fonction lowerée passe par `push_function`/`set_function` et donc satisfait
l'invariant ; une fonction synthétisée dont `current_fn_id` pointerait
ailleurs ferait lire à `current_fn_is_main` / `zero_for_promoted_return` /
`wrap_enum_return` / `async_resume_logical_ty` la **mauvaise** fonction).

**Responsabilité.** `exit.rs` devrait lire `current_fn_is_program_entry`
(déjà disponible sur `bindings`) au lieu de recalculer, supprimant à la
fois le doublon et la dépendance implicite à l'invariant id↔position dans
le chemin de terminaison.

**Fix.** Remplacer `current_fn_is_main()` par la lecture du flag
`self.state.bindings.current_fn_is_program_entry`.

---

### F4 — `arg_int` infère la largeur depuis la valeur, sans SSOT de la signature C du symbole runtime — S3 (structurel)

`call_builder.rs:98-104` :
```rust
pub fn arg_int(self, v: IntValue<'ctx>) -> Self {
    let ty = v.get_type();              // ← largeur = celle de la valeur
    self.arg(IntValue(v), IntType(ty))
}
```
La largeur déclarée de l'argument est celle de la **valeur passée**, pas
celle de la **signature C canonique** du symbole runtime. Le garde-fou de
`declare_runtime_fn` (`program_codegen.rs:326-333`) ne détecte qu'un
**conflit entre deux sites** déclarant le même symbole avec des types
différents. Il n'existe **aucune SSOT** de la signature réelle du symbole
runtime contre laquelle valider :

- un symbole déclaré par **un seul site** (ou par des sites tous
  cohéremment faux) avec `i32` là où le runtime attend `size_t`/`i64`
  passe **silencieusement** ; le runtime lit alors les 32 bits de poids
  fort indéterminés du registre size_t → **corruption de taille
  d'allocation**.

Aujourd'hui c'est **sûr en pratique** : tous les sites de taille d'alloc
passent un `i64` (`heap.rs:168,181` via `struct_size_i64`;
`transitions.rs:82` via `size_of()` qui renvoie un i64 ;
`free.rs:104` `const_int` sur `i64_type` ; `arena_inline.rs:189` `mark`
i64). Le risque est **contractuel** : la responsabilité de la largeur est
posée sur l'appelant (« le site doit `sext`/`zext` avant »), pas sur la
déclaration du symbole. Le doc du builder (lignes 89-97) reconnaît
explicitement le compromis.

**Responsabilité mal placée.** La largeur d'un argument runtime fait
partie de l'**ABI du symbole**, pas de la valeur conjoncturelle. Elle
devrait vivre à côté de `axle_common::abi::symbol` (mirror CONV-005 pour
les noms : « la signature est la SSOT de la *shape* », runtime-calls.md
l.107) sous forme d'une table `symbole → signature C`.

**Fix.** Introduire une table de signatures runtime (arité + largeurs)
dans `axle_common::abi` et faire valider `declare_runtime_fn(symbol,
fn_ty)` le `fn_ty` demandé contre cette signature de référence, et non
seulement contre le premier site observé. Transforme un misdéclare
single-site de canal silencieux en `internal_err`.

---

### F5 — Conversions `into_*_value()` non vérifiées après `build`/`build_basic` : panic (et non `internal_err`) sur drift de type de retour — S3 (latent panic)

Sites (chemin d'appel runtime) :
`heap.rs:188` (`.into_pointer_value()` après `ok_or_else`),
`transitions.rs:84` (`into_pointer_value`), `:139` (`into_int_value`),
`arena_inline.rs:167,245,257,288,341,363`, `refcount.rs:81`,
`array_free.rs:97,205,241,267`.

Chacun est aujourd'hui **cohérent** avec son `RuntimeReturn::Basic(ty)`
local (déclare `ptr` → convertit en pointeur, déclare `i64` → convertit
en int), donc correct. Mais `into_pointer_value()` / `into_int_value()`
d'inkwell sont des conversions qui **paniquent** (assertion interne) si la
`BasicValueEnum` n'est pas du genre attendu. `build`/`build_basic` ne
garantissent qu'un *basic value non-void* (le None est bien transformé en
`internal_err`, cf. `call_builder.rs:140-147` et `heap.rs:187`), **pas**
son genre. Un refactor qui changerait le `RuntimeReturn` déclaré sans
toucher le site de conversion produit alors un **panic du compilateur**
(esprit CONV-023), pas un `internal_err` typé.

**Fix.** Fournir des helpers `expect_pointer_value(v) -> Result<…,
CodegenError>` / `expect_int_value(v)` (sur le modèle de
`expect_pointer("…")` déjà utilisé ailleurs, p.ex. `transitions.rs:79`)
et router ces conversions par eux. Sévérité basse (cohérence
intra-fonction), mais c'est le dernier maillon non-`Result` du chemin
runtime.

---

## Responsabilités mal placées

1. **Promotion de `main` dupliquée dans `emit_default_return`** (F1) — la
   promotion est une décision sema (`effective_return_type`). Le site de
   terminaison la re-dérive depuis le champ brut au lieu de lire le
   résultat unique du promoteur. Doit consommer une seule source.

2. **Slice ABI des paramètres scindée entre `declare` et `bind`** (F2) —
   `abi_param_slice` (declare) décide quels params forment la signature
   LLVM ; `bind_parameters` réénumère indépendamment la liste complète.
   La décision « quels params sont dans la signature » doit être
   single-source, consommée des deux côtés.

3. **`exit.rs` re-dérive « is main » + re-fetch la fonction courante**
   (F3) — au lieu d'utiliser le flag `current_fn_is_program_entry` posé à
   l'entrée du corps, `current_fn_is_main()` refait un lookup
   `hir.functions[current_fn_id.0]`, réintroduisant une dépendance à
   l'invariant id↔position dans le chemin de terminaison.

4. **Largeur de l'argument runtime portée par le site d'appel** (F4) —
   `arg_int` infère la largeur depuis la valeur ; cette largeur est en
   réalité une propriété de l'ABI du symbole et devrait être validée
   contre une SSOT de signatures runtime, pas contre le premier site.

---

## Doublons

- **« is-main » × 3** : flag `current_fn_is_program_entry`
  (`emit_body.rs:82`, lu par `unwind.rs:41`) ; méthode
  `current_fn_is_main()` (`exit.rs:177`) ; tests en ligne
  `f.name == fn_name::MAIN` (`emit_body.rs:82,92`, `return_policy.rs:25,64`).
- **Promotion `main` × 2** : `effective_return_type` (fallback robuste,
  `return_policy.rs:23-35`) vs `emit_default_return` (champ brut,
  `:63-66`).
- **Lookup `hir.functions[current_fn_id.0]` répété** dans `exit.rs` :
  `current_fn_is_main` (177), `wrap_enum_return` (201),
  `async_resume_logical_ty` (217), `zero_for_promoted_return` (232) —
  quatre re-résolutions de « la fonction en cours de lowering » alors que
  `&f` est déjà threadé dans `emit_body`. Un seul accès mis en cache (ou
  threadé) supprimerait la dépendance répétée à l'invariant id↔position.

(Note : ces doublons ne sont pas des copies de *messages* d'erreur ni de
constantes ABI — ils sont conformes CONV-005/008 sur ce plan ; ce sont
des recalculs du même *fait* runtime, le canal de drift visé par
CONV-001/004.)

---

## Synthèse priorisée

| Prio | Finding | Sévérité | Action recommandée |
|---|---|---|---|
| 1 | **F1** promotion `main` divergente | S2 (latent miscompile ; IR déjà fausse en fixture) | Single-source la promotion : `emit_default_return` lit le résultat de `effective_return_type(f)`, ne re-dérive pas du champ brut. |
| 2 | **F2** strip/bind sans assert | S3 (latent corruption ABI) | `debug_assert_eq!(llvm_fn.count_params(), f.params.len())` dans `bind_parameters` + extraire `abi_param_slice` partagé declare↔bind. |
| 3 | **F4** largeur `arg_int` sans SSOT | S3 (structurel) | Table `symbole → signature C` dans `axle_common::abi` ; `declare_runtime_fn` valide contre elle. |
| 4 | **F3** « is-main » ×3 | S3 (doublon/robustesse) | `exit.rs` lit `current_fn_is_program_entry` au lieu de recalculer. |
| 5 | **F5** `into_*_value()` non vérifié | S3 (latent panic) | Helpers `expect_pointer_value`/`expect_int_value -> Result`. |

**Verdict du périmètre :** aucun bloquant en production *aujourd'hui*
(les invariants sema amont — `main_signature::run`, `is_native` sur les
ctors strippés, largeurs i64 — tiennent). Mais F1 est déjà
observablement fausse sur fixture et F2 est une corruption ABI à un
refactor de distance, tous deux faute d'avoir une **source unique** du
fait concerné. La consolidation recommandée est partout la même : un fait
= un calcul, verrouillé par assert ou par lecture du champ stampé.
