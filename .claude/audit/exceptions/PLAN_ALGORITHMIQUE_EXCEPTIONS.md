# Plan algorithmique — Sous-système d'exceptions Axle

> Compagnon de `RAPPORT_AUDIT_EXCEPTIONS.md`.
> Contient : (1) l'**arbre d'appel complet** du sous-système exception, par
> phase, avec chaque cas traité et les nœuds défectueux marqués ❌ ;
> (2) le **plan de correction surgical** par bug ; (3) le **plan de
> refactor architectural** (split / helpers / constantes / responsabilités /
> facilitation des optimisations HIR).
> Aucune nouvelle fonctionnalité : consolidation pure.

---

## Partie I — Arbre d'appel complet (état actuel + cibles)

Convention :
- `fn_name(...)` = fonction existante, nom réel dans la codebase.
- **`fn_name(...)`** en gras = fonction/helper **à créer** (refactor).
- ❌ = nœud porteur d'un bug (réf. au rapport).
- ⓘ = note de responsabilité / invariant.

### I.1 — Phase SEMA : `AST → HIR` (déclarations d'exceptions)

```
SemaPipeline::run                                   (hir_builder/pipeline/orchestrate.rs)
├─ synthesize()
│  └─ synthesis::synthesize_user_class_bases(ctx, ast)
│     │  ⓘ tourne AVANT preregister_ids → fige program.types.len() (invariant name→id)
│     └─ pour chaque `extends T` / type de champ / param :
│        └─ stdlib_class::synthesize(ctx, name, span)         (stdlib_class/synthesize.rs)
│           ├─ lookup_type(name) ───────────── court-circuit si déjà synthétisée
│           ├─ free_function::synthesize ─────── (factories/builtins) → None pour les classes
│           ├─ find_class_any_module(name) ───── métadonnées stdlib
│           ├─ lower_fields(export)              → (own_fields, own_layout)
│           ├─ parent_id = synthesize(parent_name)   ◀── RÉCURSION base-d'abord (idempotente)
│           ├─ parent_layout = field_layouts[parent_id]
│           ├─ ░░ aplatissement inline (dédup own shadows inherited) ░░  ──┐ DUP-01
│           ├─ push_type(Class { base: None ❌ BUG-EXC-01, fields: aplaties, … })
│           │      ⓘ DOIT être `base: parent_id`
│           ├─ classification heap-vs-handle :
│           │    is_exception_heap = STDLIB_EXCEPTION_NAMES.contains(name)
│           │                       || extends ∩ EXCEPTION_CLASS_ROOTS
│           │                       || parent_is_exception
│           │    └─ si exception → add_stdlib_exception_class(id)
│           ├─ field_layouts.insert(id, layout)
│           ├─ register_methods(...)
│           └─ ctor : (is_exception_heap, message_field_index) →
│                ├─ (true, Some) → register_exception_ctor   (corps : this.message = message)
│                └─ sinon        → register_synthetic_ctor    (stub natif _new)
│
├─ register_names()
│  ├─ passes::preregister_ids(ctx, ast)
│  └─ passes::preregister_signatures(ctx, ast)
│
├─ lower_bodies()
│  └─ passes::lower_declarations → walk_declarations(LowerDeclarationsVisitor)   ⓘ ORDRE SOURCE
│     ├─ [class/exception] type_def::class::class_def(id, decl, span)            (type_def/class.rs)
│     │  ├─ lower_class_members(decl)            → fields/layout/method_ids/method_table
│     │  ├─ lower_class_inheritance(decl)
│     │  │  ├─ base = resolve_inherited_type(base_class)
│     │  │  │    └─ (user lookup) | (stdlib lazy synth) | E0014 undefined_type
│     │  │  └─ si !is_exception ∧ base ⊆ Exception → class_extends_exception_forbidden (E0001)
│     │  ├─ prepend_base_fields(base_id, own_fields, own_layout)
│     │  │    └─ field_layouts[base_id] ? aplatir : RETOUR own-only ❌ BUG-EXC-02
│     │  │       (eager ; perd l'héritage si base utilisateur déclarée plus bas)
│     │  └─ record_field_layout_with_vis(id, layout)
│     │
│     └─ [statements d'un corps de fonction] convert_statement(...)
│        ├─ [throw] stmt::exceptions::throw(value, span)         (hir_builder/stmt/exceptions.rs)
│        │  ├─ ctx.program.uses_exceptions = true   ⓘ gate du prologue d'enregistrement
│        │  ├─ v = lower_thrown(value)
│        │  │   ├─ ExpressionKind::New      → throw_new_redundant (E0001) + recover
│        │  │   ├─ FunctionCall(Identifier) → is_constructible_type ? new_expr : convert_expression
│        │  │   └─ _                        → convert_expression
│        │  ├─ si !v.ty.is_pointer_like()   → throw_not_throwable
│        │  ├─ thrown_class = v.ty.peel_class_id()
│        │  └─ HirThrowStmt { value: v, thrown_class }
│        ├─ [try/catch] stmt::exceptions::try_catch(try, catches, finally, span)
│        │  ├─ uses_exceptions = true
│        │  ├─ try_hir = block::convert(try)
│        │  ├─ lower_catch(c) ∀ c
│        │  │   ├─ exception_types = resolve_type(t) ∀ t
│        │  │   ├─ exc_ty = (1 type) ? type : Exception   (LUB approx multi-catch)
│        │  │   ├─ local = alloc_local_id ; current_locals.push(HirLocal)  ⓘ slot codegen
│        │  │   └─ body = with_scope(declare(var) ; block::convert(body))
│        │  └─ finally_block = finally.map(block::convert)
│        ├─ [try(resources)] stmt::exceptions::try_resources(...)
│        │  └─ with_scope(lower_resource ∀ r ; body sans scope sup.)
│        └─ [super(...)] stmt::misc::super_call → resolve_super_target → HirSuperCall
│
├─ run_blocking_checks()  → … → exception_check::check(program, errors)   (hir_checks/exception_check.rs)
│  └─ ∀ fonction utilisateur :
│     own = { noms de f.throws }
│     ExceptionVisitor.visit_block(f.body)
│     ├─ visit_stmt(TryCatch tc)
│     │  ├─ ∀ catch ∀ ty : type_is_throwable(ty) ? : catch_non_throwable (E0001)
│     │  ├─ push catch_stack( { noms de tc.catches } )
│     │  ├─ walk try_block ; walk chaque catch.body
│     │  ├─ pop
│     │  └─ walk finally_block  ⓘ hors région protégée (E0005 si throw checked non couvert)
│     ├─ visit_stmt(Throw t)
│     │  ├─ chain = thrown_name_chain(t.value.ty)   ❌ s'arrête au stdlib (base None) → cf BUG-EXC-01
│     │  ├─ !type_is_throwable → throw_non_exception (E0001)
│     │  └─ is_checked(chain) ∧ !is_covered_chain(chain, own, catch_stack) → unhandled_thrown_checked (E0005)
│     └─ visit_expr(Call c)
│        └─ ∀ callee.throws : chain = thrown_name_chain ; is_checked ∧ !is_covered_chain
│             → unhandled_exception_from_call (E0005)   ❌ faux positif possible (BUG-EXC-01)
│     helpers : type_is_throwable → class_is_throwable(base_chain)
│              callee_fid (Function/Method/Constructor ; Builtin/Lambda/Import → None)
│              is_checked  → CHECKED_EXCEPTION_NAMES (par nom, contourne base None)
│              is_covered_chain (polymorphe vers le haut)
│
└─ run_analyses() → analysis::run_all(program)
   ├─ subclass_closure::run(program)                  (hir_analyses/subclass_closure.rs)
   │  └─ ∀ parent ∈ classes : closure[parent] = [parent] ++ { sub | class_extends(sub, parent) }
   │     └─ class_extends → base_chain.skip(1)   ❌ base None côté stdlib → closure plate (BUG-EXC-01)
   ├─ may_throw::run(program)
   └─ purity / termination / ffi_string_ownership / …
```

### I.2 — Phase CODEGEN : `HIR → LLVM IR` (exceptions)

```
emit_body(main)
└─ main_prologue::emit_class_registry(cg)              (functions/main_prologue.rs)
   └─ ∀ Class où class_is_throwable(id) :
      axle_register_exception_class(name_ptr, id)      ⓘ peuple le registre nom→id

dispatch_stmt::lower (HirStmtKind)
├─ [Throw] exceptions::throw::lower_throw(cg, throw)            (exceptions/throw.rs)
│  ├─ v = lower_expr(value) ; ptr = v as PointerValue (sinon internal_err)
│  ├─ class_id = throw.thrown_class.map(|t| t.0)
│  ├─ SI try_catch_stack.last() = Some(scope) :        ── chemin in-scope (compile-time)
│  │  ├─ emit_finallies_above_depth(scope.finally_depth)
│  │  ├─ emit_cleanups_above_depth(scope.cleanup_depth)
│  │  └─ scope.store_and_branch(ptr, class_const)       → branch dispatch_bb
│  └─ SINON :                                           ── chemin abort
│     ├─ emit_finallies_above_depth(0)
│     ├─ unwind_chain::run(cg)
│     ├─ stdlib_exception_name(value.ty) ?
│     │  ├─ Some(name) → emit_native_throw_and_unwind(name, ptr)
│     │  │    ├─ message = load ptr@offset0  ⓘ ABI ExceptionPayload { message, type_id }
│     │  │    ├─ axle_native_throw(name_ptr, message)
│     │  │    └─ emit_unwind_terminator
│     │  └─ None → emit_runtime_throw(ptr, class_id)
│     │       ├─ emit_runtime_stash → __axle_throw(ptr, class_id)
│     │       └─ emit_unwind_terminator
│
├─ [TryCatch] exceptions::try_catch::lower_try_catch(cg, try, catches, finally)
│  ├─ layout = TryCatchLayout::allocate(...)            (exceptions/try_layout.rs)
│  │    value_slot, class_slot, dispatch_bb, exit_bb, handler_bbs[], rethrow_bb, finally_bb?
│  ├─ si finally → finally_stack.push(fb.clone())
│  ├─ emit_try_body_with_scope(layout, try)             (exceptions/dispatch.rs)
│  │    push TryScope{value_slot,class_slot,dispatch_bb,cleanup_depth,finally_depth}
│  │    lower_block(try) ; pop ; branch_if_live(finally_bb | exit_bb)
│  ├─ emit_dispatch_chain(function, layout, catches)
│  │    cls = load class_slot
│  │    si catches vide → branch rethrow_bb
│  │    ∀ catch[i] :
│  │      ids = ⋃ catch_id_set(ty.peel_class_id()) ∀ ty   ❌ closure plate stdlib (BUG-EXC-01)
│  │      cond = match_any_id(cls, ids, i)  (icmp eq OR-chaîné)
│  │      cond_br handler_bbs[i] / next
│  ├─ emit_catch_handlers(layout, catches)
│  │    ∀ catch[i] : bind var ← load value_slot ; lower_block(body) ; branch_if_live(finally|exit)
│  ├─ si finally → finally_stack.pop()
│  ├─ emit_rethrow_tail(layout, finally)
│  │    position rethrow_bb ; (finally inline si présent) ; reload value+class
│  │    └─ rethrow_exception(value, class_id)
│  │         ├─ outer = try_catch_stack.last() ? emit_cleanups_above_depth ; outer.store_and_branch
│  │         └─ sinon unwind_chain::run ; __axle_throw ; emit_unwind_terminator
│  └─ si finally → position finally_bb ; lower_block(fb) ; branch_if_live(exit_bb)
│
└─ (après chaque appel de fonction) expr::calls::… 
   └─ exceptions::post_call_check::emit_post_call_unwind_check(cg)  (si may_throw du callee)
      ├─ si current_block terminé → skip
      ├─ has_exc = axle_has_exception()
      ├─ cond_br unwind_bb / normal_bb  (+ BranchProfile::ExceptionUnwind, cold 1/2000)
      ├─ unwind_bb :
      │  ├─ SI try_catch_stack.last() = Some(scope) :
      │  │  ├─ class_val = axle_current_exception_class_id()   (non-clearing)
      │  │  ├─ ptr_val   = axle_take_exception()                (clear)
      │  │  ├─ emit_finallies_above_depth(scope.finally_depth)
      │  │  └─ emit_cleanups_above_depth ; scope.store_and_branch(ptr_val, class_val)
      │  └─ SINON : emit_finallies_above_depth(0) ; emit_unwind_propagation
      └─ normal_bb : (suite)

catch_id_set(program, expected)                          (exceptions/mod.rs)
└─ subclass_closure[expected] ? .map(id→u32) : [expected.0]   ❌ source du polymorphisme cassé stdlib

emit_unwind_terminator(cg)                               (exceptions/unwind.rs)
├─ main → axle_unhandled_exception() ; unreachable
└─ sinon → return undef(ret_ty)   (le poll de l'appelant ramasse)
```

### I.3 — Phase RUNTIME (`crates/axle_runtime/src/exception.rs`)

```
ACTIFS (émis par codegen) :
  __axle_throw(ptr, class_id)            stash thread-local, retourne normalement
  axle_has_exception() -> bool           poll rapide
  axle_take_exception() -> ptr           load + clear (ptr + class_id)
  axle_current_exception_class_id()->i32  load class_id sans clear
  axle_unhandled_exception() -> !        print + arena_free_all + exit 1
  axle_register_exception_class(name,id) registre nom→id (RwLock<HashMap>)
  axle_native_throw(name, msg)           lookup id par nom (strip "mod::") + placeholder + __axle_throw
                                         └─ ExceptionPayload{message,type_id} (16o, asserts LP64)

MORTS (jamais émis par codegen, pas de surface .axle) ❌ DEAD-01 :
  axle_current_exception() -> ptr        (lecture sans clear) + entrée catalogue morte
  axle_clear_exception()                 (reset slot)
```

---

## Partie II — Plan de correction surgical (par bug)

> Principe : **diff minimal**, une cause = un correctif, chaque correctif
> assorti de son risque et des tests qui le verrouillent. Ordre conseillé :
> Fix-01 → Fix-02 → Refactor-A (fusionne les deux chemins corrigés) →
> Fix-03 → Fix-04..08.

### Fix-01 — `base: parent_id` sur les classes stdlib synthétisées (BUG-EXC-01)

**Cible** : `hir_builder/stdlib_class/synthesize.rs`, le `push_type(HirTypeDef::Class { … })`.

**Action** : remplacer `base: None` par `base: parent_id` (le `parent_id`
déjà calculé pour `parent_layout`).

**Effet** : `base_chain` rejoint la racine pour toute la hiérarchie stdlib
⇒ `class_extends` correct ⇒ `subclass_closure` lie les sous-classes stdlib
à leurs parents ⇒ le dispatch codegen capture polymorphiquement
(`catch e : Exception` attrape `IOException`, etc.) ⇒ `thrown_name_chain`
remonte la chaîne complète ⇒ le **faux positif E0005** disparaît.

**Risques à vérifier (3) :**

1. **Pas de double-comptage de champs.** Codegen lit `def.fields` (déjà
   aplaties) pour la layout ; `base` ne sert qu'au RTTI/dispatch — exactement
   l'invariant des classes utilisateur (`remaining.md` §3.2). ✅ sûr par
   construction.
2. **`synth_dtor` ne doit pas chaîner le dtor de base.** Vérifier que
   `hir_builder/synth_dtor.rs` libère la layout **aplatie** sans appeler le
   dtor du `base` (sinon double-free, cf. §3.2). Les exceptions ne portent
   aujourd'hui que `message` (ptr string), donc pas de champ « owned » à
   libérer, mais le test doit confirmer qu'aucun `super`-dtor n'est émis du
   seul fait que `base` est désormais `Some`.
3. **`class_is_throwable` inchangé** : chaque classe stdlib est déjà
   individuellement dans `stdlib_exception_classes`, donc le résultat ne
   change pas (la chaîne devient juste cohérente). ✅

**Tests de verrouillage** (à ajouter en `compile_pass`) :

- `catch e : Exception` attrape une `IOException` levée via appel.
- `catch e : IOException` attrape une `FileNotFoundException` levée via appel.
- `try { raise_fnf() } catch e : IOException {}` **sans** `throws` sur
  l'enclosing : zéro E0005.

**Tests de non-régression** : `io_exceptions.axle`, `runtime_exceptions.axle`
(capture par type exact) doivent rester verts ; closure stdlib s'enrichit
sans casser l'exact-match (la closure **inclut toujours** `[expected]` en
tête).

**Simplification consécutive (optionnelle, sûre)** : une fois `base`
correct, `is_checked` peut continuer à s'appuyer sur `CHECKED_EXCEPTION_NAMES`
(la distinction checked/unchecked **reste** une classification par nom, pas
une atteignabilité de base — ne pas la convertir en marche de chaîne). En
revanche le commentaire « *stdlib classes don't carry their base link* »
devient faux et doit être réécrit.

---

### Fix-02 — Aplatissement de layout indépendant de l'ordre (BUG-EXC-02)

**Cible** : `hir_builder/type_def/class.rs::prepend_base_fields` (et son
jumeau dans `synthesize.rs` — voir Refactor-A qui les fusionne).

**Choix d'implémentation (recommandé : option B, alignée sur les méthodes) :**

- **Option A — pré-passe topologique.** Avant `lower_bodies`, calculer un
  ordre topologique des classes utilisateur par chaîne `base`, et appeler
  `class_def` dans cet ordre. Coût : une passe de tri ; risque : interagit
  avec l'invariant name→id (préférer ne pas réordonner `program.types`,
  seulement l'ordre de *traitement*).
- **Option B — résolution paresseuse des champs hérités** (symétrique à
  `resolve_method`). Au lieu d'aplatir *eager* en lisant `field_layouts`,
  résoudre la layout héritée **à la demande** via une fonction qui marche
  `base_chain` et compose les layouts propres déjà enregistrées, en
  acceptant que la base puisse être traitée après. Concrètement : séparer
  en **deux passes**
  - passe 1 : enregistrer la **layout propre** (own only) de chaque classe ;
  - passe 2 : **`flatten_layout_in_base_order(id)`** qui produit
    `def.fields` aplaties en remontant `base_chain` (déjà borné contre les
    cycles), réécrite une fois toutes les own-layouts connues.

  Cette option élimine le fallback silencieux et **réutilise** le même
  invariant order-independent que les méthodes.

**Effet** : une sous-classe (exception ou non) peut être déclarée avant sa
base utilisateur sans perdre les champs hérités ni `message`.

**Risque** : la passe 2 doit tourner **avant** `synth_dtor` et avant les
checks qui lisent `def.fields` ; respecter l'ordre de
`pipeline/orchestrate.rs`. Le tri est borné par `MAX_INHERITANCE_DEPTH`.

**Tests** : sous-classe d'exception utilisateur déclarée **avant** sa base
→ `e.message` correct + champ propre correct ; un test structurel
(« layout aplatie identique quel que soit l'ordre de déclaration »).

---

### Fix-03 — Corriger les *hints* E0001 vers la grammaire à corps (BUG-EXC-03)

**Cible** : `error/msg/exception.rs` (`throw_non_exception`,
`class_extends_exception_forbidden`) + commentaires
`type_def/class.rs:234` et `:290`.

**Action** : remplacer toute mention de `exception {name}(...)` par la
forme réelle, p. ex. :

> *« Declare it with `exception {name} { … constructor(...) { … } }` —
> an `exception` declares its fields and constructor in its body, not via
> a `(params)` shorthand. »*

**Effet** : un utilisateur qui suit le *hint* obtient du code qui **parse**.
**Risque** : nul (chaîne de message). **Test** : éventuel snapshot ariadne
de l'E0001 (cf. roadmap §16.3) pour figer le texte.

---

### Fix-04 — Réconcilier la doc codegen des exceptions (DOC-01)

**Cible** : `.claude/docs/codegen/lowering/exceptions.md` (table « Runtime
ABI symbols ») + alignement avec `docs/src/internals/exception-dispatch.md`.

**Action** :
- Supprimer la ligne `symbol::THROW = axle_throw` / `THROW_INTERNAL` ; la
  remplacer par la réalité : `symbol::THROW = __axle_throw` (unique entrée),
  et préciser que `fn_name::AXLE_THROW = "axle_throw"` est un **alias
  resolver** mappé vers `__axle_throw` (pas une façade runtime).
- Ajouter les symboles manquants à la table codegen :
  `axle_current_exception_class_id`, `axle_unhandled_exception`.
- Source de vérité : `axle_common/src/abi/symbol.rs` + `runtime_fn.rs`.

**Risque** : nul (doc). **Vérif** : `grep` de cohérence symbole-par-symbole
entre les deux docs et `symbol.rs`.

---

### Fix-05 — Décâbler/supprimer `axle_current_exception` & `axle_clear_exception` (DEAD-01)

**Cible** : `runtime/exception.rs` (les deux `#[no_mangle]`),
`axle_common/abi/symbol.rs` + `fn_name.rs` (constantes `CURRENT_EXCEPTION`,
`CLEAR_EXCEPTION`), `runtime_attrs.rs` (entrée catalogue `CURRENT_EXCEPTION`),
les tests d'attribut qui les référencent (`exception_pollers_are_readonly`).

**Action (préférée : suppression)** :
- supprimer les deux fonctions runtime + leurs constantes ABI + l'entrée
  catalogue + retirer `CURRENT_EXCEPTION` de la liste du test
  `exception_pollers_are_readonly` (garder `HAS_EXCEPTION` et
  `CURRENT_EXCEPTION_CLASS_ID`).
- conserver `CURRENT_EXCEPTION_CLASS_ID`, `TAKE_EXCEPTION`, `HAS_EXCEPTION`
  (réellement émis).

**Action alternative (si l'on veut garder une API runtime future)** :
documenter `axle_current_exception`/`axle_clear_exception` comme « non
câblés au codegen — réservés » et **retirer** l'entrée catalogue morte (un
attribut sur un symbole jamais déclaré est du bruit).

**Risque** : si un test runtime appelle directement ces symboles, il faut le
mettre à jour (les tests `exception.rs` lignes ~470+ les utilisent). **Vérif** :
`cargo test -p axle_runtime`.

---

### Fix-06 — Fermer `remaining.md` §4.4 / §4.5 (DOC-02)

**Cible** : `.claude/roadmap/remaining.md`.

**Action** : marquer §4.4 (placeholder 24o → `ExceptionPayload` 16o typé +
asserts) et §4.5 (message désormais écrit) comme **CLOSED**, en pointant le
test `exception_message_preserved.axle`. Conserver le **tripwire #14**
(« thread-local zeroed placeholders »). **Risque** : nul. **Vérif** :
exécuter le test avant de fermer.

---

### Fix-07 — Réparer le doc-comment `naming.rs` (DOC-03)

**Cible** : `axle_hir/src/naming.rs`, bloc au-dessus de
`CHECKED_EXCEPTION_NAMES`.

**Action** : scinder le commentaire fusionné — replacer la description de
`STDLIB_EXCEPTION_NAMES` au-dessus de `STDLIB_EXCEPTION_NAMES`, et ne laisser
au-dessus de `CHECKED_EXCEPTION_NAMES` que la description « subset
checked ». **Risque** : nul.

---

### Fix-08 — Documenter la dépendance implicite `axle_doc` (DUP-02)

**Cible** : `axle_doc/src/extract/walker.rs::parse_exception`.

**Action** : ajouter un doc-comment « *Doit suivre la grammaire de
`axle_parser::declarations::structs::exception` — re-implémentation
volontairement découplée ; toute évolution de la grammaire `exception` doit
être répercutée ici.* » + un test de coïncidence minimal sur un échantillon
`exception Foo extends IOException { … }`. **Risque** : nul.

---

## Partie III — Plan de refactor architectural

> Aligné sur les consignes : split thématique cohérent, helpers pour les
> doublons, constantes centralisées, respect des responsabilités, et
> facilitation des optimisations HIR avant LLVM. **Aucune feature.**

### Refactor-A — Helper unique d'aplatissement de layout héritée (résout DUP-01 + INC-01, support de Fix-02)

**Problème** : `type_def::class::prepend_base_fields` et la boucle inline de
`stdlib_class::synthesize` dupliquent l'algorithme (dédup own-shadows +
préfixe). Span incohérent ((0,0) vs site d'appel).

**Cible** : extraire dans `hir_builder/type_def/layout.rs` (nouveau fichier
thématique sous `type_def/`) :

```
pub(in crate::hir_builder) fn flatten_inherited_layout(
    base_layout: &[FieldLayoutEntry],
    own_fields: Vec<HirField>,
    own_layout: Vec<FieldLayoutEntry>,
    inherited_span: Span,        // ⓘ span de la sous-classe, pas (0,0)
) -> (Vec<HirField>, Vec<FieldLayoutEntry>)
```

- `class_def` et `synthesize` l'appellent tous les deux.
- Unifie le span (Fix-02 + INC-01).
- Devient le point unique où brancher la résolution order-independent
  (Fix-02 option B : `flatten_layout_in_base_order` s'appuie dessus).

**Responsabilité** : la composition de layout vit dans `type_def/`, pas
éclatée entre la synthèse stdlib et le lowering de classe.

### Refactor-B — Regrouper la **politique d'héritage** des classes/exceptions

**Problème** : la connaissance « comment l'héritage se câble » est
dispersée : `class_def` (base + flatten), `synthesize` (base ❌ + flatten),
`subclass_closure` (closure), `class_extends`/`base_chain` (axle_hir),
`exception_check` (chaîne par nom). C'est la dispersion qui a permis à
BUG-EXC-01 de survivre (un chemin renseigne `base`, l'autre non).

**Cible** : introduire un invariant **explicite et testé** :
> *« Toute `HirTypeDef::Class` synthétisée OU lowerée renseigne `base` à son
> parent direct (s'il existe) ET aplatit les champs hérités dans
> `fields`. »*

- Ajouter à `crates/axle_sema/tests/invariants.rs` (ou
  `axle_hir/src/program/invariants.rs`) un **invariant croisé** :
  « pour toute classe avec un parent (déterminé par la métadonnée stdlib ou
  l'AST `extends`), `class_base(id).is_some()` ». Cet invariant aurait
  **détecté BUG-EXC-01** automatiquement.
- Ce verrou rend impossible la réapparition silencieuse de `base: None`.

### Refactor-C — Centraliser les constantes encore en dur du sous-système

Audit des valeurs « magiques » liées aux exceptions :

- ✅ Symboles ABI : déjà centralisés (`abi/symbol.rs`, `abi/fn_name.rs`,
  `abi/runtime_fn.rs`).
- ✅ Messages d'erreur : déjà centralisés (`error/msg/exception.rs` via
  `def_error!`).
- ✅ Labels LLVM : déjà centralisés (`labels::LL_TRY_*`, `ll_try_*`).
- ✅ Listes de noms : `EXCEPTION_CLASS_ROOTS`, `CHECKED_EXCEPTION_NAMES`,
  `STDLIB_EXCEPTION_NAMES` dans `axle_hir::naming`.
- ⚠️ **`ExceptionPayload` offset 0 du `message`** : codegen
  (`emit_native_throw_and_unwind` : `load ptr@offset0`) et runtime
  (`#[repr(C)] ExceptionPayload`) encodent **séparément** l'hypothèse
  « message est le champ 0 ». Aujourd'hui verrouillé côté runtime par
  `assert!(offset_of!(message)==0)`, mais **pas** côté codegen.
  → **Action** : exporter une constante `EXCEPTION_MESSAGE_FIELD_INDEX = 0`
  dans `axle_common::abi` (ou `axle_hir::naming`) et la consommer des deux
  côtés, pour qu'un futur réordonnancement casse à la compilation et non au
  runtime. (Renforce le tripwire de layout cross-crate déjà commenté.)
- ⚠️ Le **sentinel `u32::MAX`** pour « pas de class id » est répété
  (codegen `class_id.unwrap_or(u32::MAX)`, runtime `Cell::new(u32::MAX)`).
  → exporter `NO_CLASS_ID: u32 = u32::MAX` dans `axle_common::abi`.

### Refactor-D — Split de `runtime/exception.rs` (MIN-01)

**Cible** : passer de `crates/axle_runtime/src/exception.rs` (555 l.) à un
sous-module thématique `crates/axle_runtime/src/exception/` :

```
exception/
├─ mod.rs           ré-exports + doc du modèle de polling
├─ slot.rs          thread-locals + __axle_throw / has / take / current_class_id
├─ registry.rs      EXCEPTION_REGISTRY + register_exception_class
├─ native_throw.rs  axle_native_throw + ExceptionPayload + PLACEHOLDER/MESSAGE_BUF + asserts
└─ panic.rs         axle_panic_msg / axle_panic_oob / axle_unhandled_exception
```

- Respecte CONV-017 (≤ 450 lignes/fichier) et la consigne « split par
  thématique-action, ranger les enfants ».
- Au passage : suppression des morts (Fix-05) si l'option suppression est
  retenue.

### Refactor-E — Faciliter l'optimisation HIR des exceptions avant LLVM

L'utilisateur veut pouvoir optimiser le HIR **avant** LLVM plus facilement.
Le sous-système exception offre deux leviers **sans feature** :

1. **`HirFunction.may_throw` est déjà la donnée stampée par sema**, lue par
   codegen pour sauter le poll post-call (`emit_post_call_unwind_check`) et
   poser `nounwind`. ⓘ **Invariant à préserver** : codegen ne doit **jamais**
   re-dériver `may_throw` (contrat « sema décide, codegen transcrit »). Le
   gate `uses_exceptions` (posé dans `stmt::exceptions`) joue le même rôle
   pour le prologue d'enregistrement. → Documenter ce contrat dans
   `.claude/docs/codegen/lowering/exceptions.md` à côté de Fix-04.

2. **`HirCallExpr` ne porte pas encore `CallEffect{throws,…}`** (roadmap
   §5.8 / §6.2). Aujourd'hui la décision « émettre le poll » se reconstruit
   à partir de `may_throw` + type au site d'appel, dispersée. **Sans
   introduire de feature**, le refactor consiste à **déplacer** cette
   décision dans une donnée HIR stampée par une passe sema dédiée
   (`analysis/call_effects.rs`), pour que :
   - codegen lise un booléen `call.effect.throws` au lieu de re-calculer ;
   - une future passe d'optimisation HIR (élision de poll sur appels prouvés
     non-throwing en contexte) ait un point d'accroche unique.
   → C'est un **refactor de localisation de décision**, pas une
   fonctionnalité ; il aligne le sous-système exception sur le contrat
   architectural et **prépare** l'optimisation HIR demandée.

3. **`subclass_closure` est déjà l'idiome « calcule une fois en sema, lis en
   codegen »** — bon modèle. Après Fix-01, c'est l'unique source de vérité
   du dispatch ; conserver ce design (ne pas re-marcher la chaîne en codegen).

---

## Partie IV — Invariants à préserver & garde-fous

À **ne pas** régresser (et à compléter) :

1. **HIR seule voie de codegen** — `analyze*` rend `HirProgram` ; pas de
   `TypedProgram`.
2. **`try_catch_basic.axle` + `try_catch_caught.axle` +
   `try_catch_function_throw.axle`** compilent et tournent end-to-end
   (invariant explicite `remaining.md` §13).
3. **`subclass_closure` inclut toujours `[expected]` en tête** — l'exact-match
   ne doit jamais régresser, même après Fix-01.
4. **`ExceptionPayload { message, type_id }`** : layout LP64 verrouillée par
   asserts ; ajouter le verrou **côté codegen** (Refactor-C).
5. **Contrat « sema décide, codegen transcrit »** pour `may_throw` /
   `uses_exceptions` / `subclass_closure` (Refactor-E).
6. **Tests `compile_fail`** (Axle volontairement défectueux ⇒
   `result.is_failed`) inchangés : E0005, throw `new` rejeté, multi-catch
   non-throwable, finally-throws non couvert, `class … extends Exception`
   interdit.
7. **Nouvel invariant croisé** (Refactor-B) : toute classe avec parent a
   `base = Some(parent)` — aurait attrapé BUG-EXC-01.

Garde-fous (tripwires) à conserver :
- #14 « thread-local zeroed placeholders » (le placeholder reste sensible).
- L'`assert!(offset_of!(ExceptionPayload, …))` runtime.
- La règle CONV-002/028 : aucun walker HIR dans codegen ; le dispatch lit
  `subclass_closure`, ne le recalcule pas.

---

## Partie V — Ordre d'exécution recommandé (checklist)

1. **Fix-01** (base stdlib) + ses tests `compile_pass` + non-régression
   `io/runtime_exceptions`. *(débloque l'héritage stdlib runtime + supprime
   le faux positif E0005)*
2. **Refactor-B** : ajouter l'invariant croisé « parent ⇒ base = Some » —
   verrouille Fix-01.
3. **Refactor-A** : extraire `flatten_inherited_layout` (dédoublonne
   class.rs/synthesize.rs, unifie le span).
4. **Fix-02** sur le helper unifié (order-independence des champs) + tests.
5. **Fix-03** (hints E0001 → grammaire à corps).
6. **Fix-04** (doc codegen ABI) + documenter le contrat may_throw/uses_exceptions.
7. **Fix-05** (suppression des morts) + maj tests runtime.
8. **Fix-06 / Fix-07 / Fix-08** (roadmap closed, doc-comment naming, note axle_doc).
9. **Refactor-C** (constantes `EXCEPTION_MESSAGE_FIELD_INDEX`, `NO_CLASS_ID`).
10. **Refactor-D** (split `runtime/exception/`), **Refactor-E** (CallEffect —
    refactor de localisation, à planifier).
11. Validation finale : `cargo build --workspace`, `cargo test --workspace`,
    `cargo clippy --workspace -- -D warnings`, `cargo fmt --check`, et tous
    les `tools/check_*.sh`.

---

*Fin du plan. Les deux fichiers (`RAPPORT_AUDIT_EXCEPTIONS.md` +
`PLAN_ALGORITHMIQUE_EXCEPTIONS.md`) forment le livrable d'audit
consolidation du sous-système d'exceptions.*
