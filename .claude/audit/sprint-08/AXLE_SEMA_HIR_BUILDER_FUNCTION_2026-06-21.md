# Audit sprint-08 — `axle_sema::hir_builder::function`

## En-tête

- **Thématique** : construction de `HirFunction` (free fn / méthode / constructeur / destructeur), abaissement des paramètres, type de retour, injection du `self` implicite, usage de `..Default::default()` pour les champs d'analyse (CONV-026).
- **Périmètre** : `crates/axle_sema/src/hir_builder/function/{mod.rs, builder.rs, lower_param.rs}` (325 + 72 + 347 lignes), avec lecture croisée de `axle_hir::program::{function.rs, binding.rs}`, `ctx/{lower_ctx.rs, snapshot.rs}`, `passes/{preregister_signatures.rs, lower_decls.rs}`, `synth_dtor.rs`, `stdlib_class/register.rs`, `hir_analyses/ctor_init.rs`.
- **Sévérité dominante** : S3 (dette / drift doc-code) — aucun crash ni faute de sûreté mémoire trouvé dans ce périmètre.
- **Risque de régression des corrections proposées** : TRÈS FAIBLE. Les corrections sont soit documentaires (CONV-035), soit l'ajout d'un override `ty` déjà présent sur 4 des 5 sites appelants, soit des tests purs. Aucune ne touche la forme du HIR émis sur le chemin nominal.

> **Re-vérification 2026-07-04 (HEAD ad2658d1)** : les 4 findings sont **RÉSOLUS** sur HEAD — Finding 1 par le SSOT `HirParameter::self_ptr` (commit `afe0ed52`), Finding 2 par le garde `is_static` de `preregister_signatures`, Findings 3/4 par la vague de tests + le rejet diagnostiqué du `@link_name` malformé. Un seul résiduel bénin, **ouvert par décision documentée** (type du `self` provisoire de la passe 2) — détail au Finding 2. Preuves fichier:ligne dans le bloc *Statut* de chaque finding.

Le contrat CONV-026 (« pas de champ d'analyse écrit à la main dans un littéral `HirFunction` ») est **respecté** : le seul littéral de `builder.rs` (l. 297-314) n'écrit que des champs de source/résolution (`id, name, kind, crate_id, params, return_type, body, throws, is_async, is_native, is_inline, is_abstract, locals, span, link_name`) et absorbe tous les champs d'analyse (`fp_mode, may_throw, returns_owned_string, uses_arena, ctor_inits_all, effective_return_type, tail_expr_returns, inline_hint, async_frame, async_owned_string_fields`) via `..Default::default()`. Vérifié contre le gardien `tools/check_no_handwritten_hir_function_literal.sh` : aucun champ sentinelle écrit explicitement. **C'est sain — ne pas « corriger ».**

---

## Findings

### Finding 1 — `HirParameter::self_param` ment sur le type qu'il « reflète » : doc-code drift + footgun latent

**Le fait.**
`axle_hir::program::binding.rs:65-74` :

```rust
/// Mirrors the spelling sema's HIR builder emits, so call sites that
/// need the same shape (the preregister-signatures pass, the stdlib
/// synthesiser, ad-hoc tests) reach for one constructor instead of
/// redeclaring every field.
pub fn self_param(class: crate::ids::TypeId, span: Span) -> Self {
    Self {
        id: ParamId::new(0),
        name: crate::naming::SELF_PARAM_NAME.to_string(),
        ty: HirType::User(class),          // <-- par VALEUR
        ownership: OwnershipKind::Borrowed,
        span,
        ..Default::default()
    }
}
```

Or le builder du périmètre, `function/builder.rs:226-243`, n'utilise JAMAIS le `ty` produit par ce constructeur — il l'écrase systématiquement par la forme pointeur :

```rust
let ty = HirType::HeapOwned(Box::new(HirType::User(binding.class_type_id)));
...
let p = HirParameter {
    id,
    ty,                                    // <-- HeapOwned<User(class)>
    ..HirParameter::self_param(binding.class_type_id, span)
};
```

Le même override est obligatoire et présent sur **tous** les autres sites de production : `hir_analyses/ctor_init.rs:131`, `hir_builder/synth_dtor.rs:175-177` (qui commente explicitement « not the by-value `User(class)` that `HirParameter::self_param` defaults to »), `stdlib_class/register.rs:39`. La doc du constructeur affirme pourtant « Mirrors the spelling sema's HIR builder emits » et « Every field is canonical at this call — there's no per-site choice to make ». C'est faux : le champ le plus important (`ty`) n'est jamais canonique et chaque site doit le re-spécifier.

**Pourquoi c'est un risque ou un bug.**
Le `self` d'une méthode/ctor/dtor traverse l'ABI comme un **pointeur** (`HeapOwned<User>`), pas par valeur. Un appelant qui fait confiance à la doc et utilise `HirParameter::self_param(class, span)` *sans* override obtiendra un param `User(class)` par valeur. Le commentaire de `synth_dtor.rs` documente précisément la conséquence : « a by-value param would mis-decode it and free garbage » — c'est-à-dire un free de pointeur mal décodé, soit une faute mémoire potentielle (S1) si jamais un nouveau site oublie l'override. C'est aujourd'hui un bug latent, pas actif, car les 4 sites de production l'écrasent ; mais la doc invite activement à reproduire le piège et viole CONV-035 (la doc doit décrire l'état réel).

**Correction / durcissement proposé (iso-sémantique).**
Deux options, toutes deux iso-sémantiques (aucun changement du HIR émis) :

1. *Préféré* — faire du constructeur la vraie source de vérité : émettre `ty: HirType::HeapOwned(Box::new(HirType::User(class)))` directement dans `self_param`, puis supprimer les overrides `ty` redondants des 4 sites (`builder.rs`, `ctor_init.rs`, `synth_dtor.rs`, `register.rs`). Cela rend la doc vraie ET corrige le seul site qui oublie l'override (voir Finding 2). C'est exactement le motif CONV-026/SSOT : un fait canonique, un seul endroit.
2. *Minimal* — si l'on craint un site qui dépend réellement du `User(class)` par valeur, garder le `ty` actuel mais corriger la doc pour dire la vérité : « `ty` is the by-value `User(class)` placeholder; every method/ctor/dtor site overrides it with `HeapOwned<User(class)>` — the pointer form crossing the ABI ».

Avant d'appliquer l'option 1, vérifier qu'aucun consommateur ne lit le `ty` du `self` produit par `preregister_signatures` en l'attendant par valeur (l'analyse de Finding 2 montre que ce site lit la mauvaise forme aujourd'hui, donc l'option 1 le *corrige* plutôt qu'elle ne le casse).

**Sévérité : S3** (drift doc-code CONV-035 + footgun latent S1 désamorcé seulement par discipline manuelle ; le risque mémoire réel ne se matérialise qu'au prochain site négligent).

> **Statut 2026-07-04 — RÉSOLU** (commit `afe0ed52`, combinaison des deux options). Le SSOT de la forme pointeur existe : `HirParameter::self_ptr(class, span)` (`axle_hir/src/program/binding.rs:116-121`) émet `HeapOwned<User(class)>` et sa doc le déclare « The single source of the form every emitted instance-method / constructor / destructor body carries ». Les sites d'émission le consomment au lieu de ré-écraser `ty` : `function/builder.rs:270-273` (`..HirParameter::self_ptr(binding.class_type_id, span)`), `synth_dtor/mod.rs:238`, `stdlib_class/register.rs`. Et la doc de `self_param` dit désormais la vérité (option 2) : « The `ty` is the by-value `User(class)`; the emission sites that pass `self` as a pointer … use `Self::self_ptr` instead » (binding.rs:93-96). Le footgun « nouveau site qui oublie l'override » est désamorcé : le constructeur pointeur est celui qu'on atteint par son nom.

---

### Finding 2 — `preregister_signatures` enregistre le `self` au mauvais type ET sans tenir compte de `static fn`

**Le fait.**
`passes/preregister_signatures.rs:71-73` enregistre la signature provisoire d'une méthode :

```rust
if let Some(class_id) = self_class {
    hir_params.push(axle_hir::HirParameter::self_param(class_id, span));
}
```

C'est le **seul** site appelant `self_param` sans override du `ty` (cf. Finding 1) : la signature pré-enregistrée porte donc un `self : User(class)` par valeur, alors que la passe 3 (`function/builder.rs`) émettra `self : HeapOwned<User(class)>`. De plus, `on_class` (l. 138-177) route **toute** `ClassMember::Method` par `record_with_self` — y compris les `static fn` — sans jamais consulter `meth.is_static` (grep `is_static` dans ce fichier : zéro occurrence). Or `function/mod.rs:129-135` (`convert_method`) n'injecte PAS de `self` pour une méthode statique. La signature provisoire d'une `static fn` compte donc un paramètre de plus (le `self` fantôme) que la fonction réelle.

**Pourquoi c'est un risque ou un bug.**
Deux divergences pré-pass-3 vs pass-3 sur la même fonction :
- *type du self* : `User(class)` (provisoire) vs `HeapOwned<User(class)>` (réel) ;
- *arité des static fn* : `1 + n` (provisoire, self compté) vs `n` (réel).

Aujourd'hui **bénin** : `lower_decls.rs:48-49` réécrit intégralement le slot via `ctx.program.set_function(reserved, hf)` avant que les vérifications de signature d'appel ne tournent sur le HIR final. La signature provisoire ne sert qu'à éviter un faux `E0006` sur les références avant-déclaration *de fonctions libres récursives*. Le risque est latent : si une future passe lisait la signature provisoire d'une `static fn` (p.ex. un check d'arité d'appel exécuté entre passe 2 et passe 3, ou un cache de signatures), elle verrait l'arité fausse — faux `E0006` ou silence d'un vrai. C'est exactement la classe d'« invariant supposé mais non vérifié » : le commentaire l. 45-46 promet « the shape every class method / constructor / destructor gets at lowering time », ce qui est faux pour les `static fn` et pour le `ty` du self.

**Correction / durcissement proposé (iso-sémantique).**
- Adopter l'option 1 du Finding 1 (faire émettre la forme pointeur par `self_param`) corrige automatiquement la divergence de *type* ici, sans changer le comportement observable (le slot est réécrit en passe 3 de toute façon — la signature provisoire devient simplement *cohérente* avec le réel).
- Pour l'arité des `static fn` : passer `meth.is_static` à `record_with_self` et n'injecter le `self` provisoire que si `!is_static` (miroir exact de `convert_method`). Ajouter un paramètre `is_static: bool` ou réutiliser un drapeau existant. Iso-sémantique car la passe 3 produit déjà l'arité correcte ; on aligne seulement le provisoire.

**Sévérité : S3** (incohérence d'invariant entre passes, désamorcée par la réécriture de slot ; aucune sortie observable affectée aujourd'hui).

> **Statut 2026-07-04 — RÉSOLU** (arité) **/ OUVERT PAR DÉCISION, bénin** (type du self provisoire).
> - **Arité des `static fn` : corrigée.** `preregister_signatures.rs:158-177` consulte `meth.is_static` : `let member_self = if meth.is_static { None } else { self_class };` (l.166), avec le commentaire miroir de `convert_method` expliquant le faux `E0006` évité (l.161-165). La signature provisoire d'une `static fn` porte exactement `n` paramètres.
> - **Type du `self` provisoire : toujours `self_param` par valeur** (`preregister_signatures.rs:73`). C'est désormais un choix **documenté** côté SSOT : la doc de `self_ptr` (binding.rs:113-115) réserve explicitement la forme par valeur « only for the pre-registration placeholder (rewritten in pass 3) and for stdlib handle-class ctors ». Le slot est intégralement réécrit par la passe 3 (`lower_decls`) avant toute vérification de signature sur le HIR final ; seul compte l'arité pour le check forward-ref, qui est correcte. Résiduel bénin — basculer la passe 2 sur `self_ptr` reste possible mais contredirait la doc de `binding.rs` (décision `afe0ed52`) ; non touché ici, signalé.

---

### Finding 3 — Aucun test unitaire pour `convert_method`, `convert_constructor`, `convert_destructor`, `extract_link_name`

**Le fait.**
Le module `function/mod.rs` n'a de tests inline (l. 213-347) que pour `convert` (free fn) : `empty_function_i32_noop`, `parameters_registered_in_scope_with_fresh_param_ids`, `body_locals_are_drained_onto_function`, `fresh_scope_between_functions`. Les quatre autres entrées publiques du périmètre n'ont **aucun** test unitaire (vérifié par grep : seules des références doc/code, aucun `#[test]`) :

- `convert_method` — chemins instance vs `static` (l. 129-135), injection du `self`, nommage `Class.method`.
- `convert_constructor` — chemin nominal ET le chemin d'erreur « classe non résolue » (l. 163-167) qui produit un stub `Free` sans params.
- `convert_destructor` — idem, chemin nominal + chemin d'erreur (l. 194-204).
- `extract_link_name` (l. 47-63) — fonction à 5 branches distinctes : annotation absente, premier arg non-positionnel, arg non-`StringLiteral`, chaîne vide, chaîne valide. Aucune n'est couverte.

CONV-032/033 exigent happy path + au moins un cas d'erreur par unité.

**Pourquoi c'est un risque ou un bug.**
`extract_link_name` est load-bearing : elle décide si un `native fn` émet `@malloc` direct ou la mangling `__axle_stdlib_*`. Une régression silencieuse (p.ex. accepter une chaîne vide, ou cesser de lire la forme positionnelle) ne serait rattrapée que par un sample e2e, pas par un test ciblé pointant la ligne fautive. Les chemins d'erreur de `convert_constructor` / `convert_destructor` (classe non résolue) sont précisément le genre de branche qui se casse sans bruit : ils construisent un `HirFunctionKind::Free` nommé `Class::__ctor` — un état un peu illégal — qui n'est protégé que par le fait qu'un `E0014` a déjà été poussé en amont.

**Correction / durcissement proposé (iso-sémantique).**
Ajouter au module de tests inline (ne change aucun code de production) :
- `test_extract_link_name_absent_returns_none`, `_named_arg_returns_none`, `_non_string_returns_none`, `_empty_string_returns_none`, `_valid_returns_symbol`.
- `test_convert_method_instance_injects_self_param`, `test_convert_method_static_has_no_self_param` (assert `hf.kind` == `StaticMethod` et `params[0].name != SELF_PARAM_NAME`).
- `test_convert_constructor_unresolved_class_emits_error_and_free_stub` (assert `ctx.errors` non vide + `hf.kind == Free`).
- `test_convert_destructor_resolved_self_is_heap_owned` (verrouille la forme pointeur du `self`, ce qui transforme Finding 1/2 en invariant testé).

**Sévérité : S3** (lacune de couverture CONV-032/033).

> **Statut 2026-07-04 — RÉSOLU.** Le module de tests inline de `function/mod.rs` (l.458-582) couvre exactement la liste recommandée :
> - `extract_link_name` : 6 tests — `test_extract_link_name_absent_returns_absent`, `_valid_returns_symbol`, `_no_arg_is_malformed`, `_named_arg_is_malformed`, `_non_string_is_malformed`, `_empty_string_is_malformed` (les 5 branches + la nominale).
> - `test_convert_method_instance_injects_self_param` (assert `Method` + `params[0].ty == HeapOwned<User(cid)>` — verrouille la forme pointeur, mod.rs:518-534) ; `test_convert_method_static_has_no_self_param` (assert `StaticMethod` + aucun `SELF_PARAM_NAME`, mod.rs:537-550).
> - `test_convert_constructor_unresolved_class_emits_error_and_free_stub` (assert `Free` + E0014, mod.rs:565-582).
> - `test_convert_destructor_self_is_heap_owned` (mod.rs:553-562) — l'invariant testé qui transforme les Findings 1/2 en tripwire, comme recommandé.
> - Bonus : `test_convert_malformed_link_name_emits_e0001` (mod.rs:504-515), le test du durcissement du Finding 4.

---

### Finding 4 — `extract_link_name` avale silencieusement un `@link_name` malformé

**Le fait.**
`function/mod.rs:47-63` : sur une annotation `link_name` présente mais malformée (pas d'arg, arg nommé, arg non-string, ou chaîne vide), la fonction `return None` sans pousser de diagnostic. Le doc-comment décrit ce comportement (« Returns `None` when … malformed »), mais le résultat côté utilisateur est qu'un `native fn` portant un `@link_name()` cassé retombe silencieusement sur la mangling standard `__axle_stdlib_*`.

**Pourquoi c'est un risque ou un bug.**
C'est un cas-limite où l'intention de l'utilisateur (lier un symbole externe précis) est silencieusement ignorée, produisant soit un symbole indéfini au link (`__axle_stdlib_*` sans corps), soit un binding erroné — sans aucun message expliquant que l'annotation a été rejetée. Ce n'est pas un masquage d'erreur au sens CONV-021/023 (pas d'`unwrap`/panic), mais une erreur silencieuse au sens « no silent errors » de la checklist pré-commit. Sévérité tempérée : `@link_name` est une surface stdlib interne (cf. `is_stdlib_module`), pas une API utilisateur courante.

**Correction / durcissement proposé (iso-sémantique-comportementalement-neutre sur le chemin valide).**
Option conservatrice (ne change pas le chemin nominal) : faire renvoyer à `extract_link_name` un `Result`/`Option` distinguant « absent » de « présent-mais-invalide », et au point d'appel (`convert`, l. 83) pousser un diagnostic `SemanticError` dédié (un E0xxx « malformed @link_name annotation ») quand l'annotation existe mais ne donne pas de symbole. Comme aucun sample valide ne porte un `@link_name` malformé, ce durcissement n'affecte aucun `compile_pass`. À cadrer : strictement parlant cela *ajoute* un diagnostic, donc à faire seulement si la contrainte « aucun changement observable » tolère l'émission d'une erreur sur une entrée aujourd'hui acceptée-mais-cassée. **Si la contrainte est stricte, se limiter au Finding 3 (tester le comportement actuel) et laisser ce durcissement en note roadmap.**

**Sévérité : S4** (qualité de diagnostic / cas-limite ; surface interne).

> **Statut 2026-07-04 — RÉSOLU** (l'option conservatrice recommandée a été appliquée). `extract_link_name` retourne l'enum à trois états `LinkName { Absent, Resolved(String), Malformed }` (`function/mod.rs:41-51`), distinguant *absent* de *présent-mais-malformé* ; au point d'appel, `convert` pousse `SemanticError::malformed_link_name(span)` sur `Malformed` au lieu de retomber silencieusement sur la mangling (mod.rs:100-111, avec le commentaire d'intention). Verrouillé par `test_convert_malformed_link_name_emits_e0001` (mod.rs:504-515). Le chemin nominal (`Resolved` / `Absent`) est inchangé — aucun `compile_pass` affecté.

---

## Axes audités SAINS (à ne pas « corriger »)

- **CONV-026 (champs d'analyse via Default)** : respecté à 100 %, vérifié contre le gardien. Le littéral `HirFunction` de `builder.rs` est exemplaire.
- **Sûreté mémoire / pointeurs** : ce périmètre ne contient aucun `unsafe`, aucun deref/cast ptr, aucune alloc/free, aucun refcount. La seule subtilité pointeur est la forme `HeapOwned<User>` du `self` (Findings 1/2), correctement appliquée sur le chemin nominal.
- **`begin_function` / reset d'ids** : pas de clobber de fonction imbriquée — `save_function_state`/`restore_function_state` existent dans `ctx/` mais ne sont appelés depuis aucun chemin de lowering (les lambdas passent par un autre mécanisme), donc le reset inconditionnel de `begin_function` est sûr : chaque fonction est abaissée jusqu'au bout avant la suivante.
- **`lower_param` doublons** : la gestion du nom de paramètre dupliqué est correcte — E0003 émis, première occurrence conservée comme binding canonique, second `ParamId` alloué mais non déclaré (cohérent avec le slot ABI). Pas de miscompile : la compilation échoue sur l'erreur.
- **`match` non exhaustifs / bras `_`** : le `match (kind_template, self_param_alloc_id)` de `builder.rs:278-295` a un bras `_ => HirFunctionKind::Free` documenté comme défensif (Method/Ctor/Dtor sans self = oubli de `with_self`). Acceptable : c'est un fallback explicite vers un état cohérent, pas un masquage de variant futur (les variants de `KindTemplate` sont tous énumérés explicitement avant le `_`). À surveiller si un 6e `KindTemplate` est ajouté.
- **Taille fichiers (CONV-017)** : 325 / 72 / 347 lignes — sous le plafond de 450.
- **Doc `//!` de module + doc des `pub(crate)`** : présentes et de qualité sur les trois fichiers.
- **SSOT messages/symboles/labels** : aucun message inline multi-ligne, aucun symbole ABI ni label LLVM hardcodé dans ce périmètre.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Effort | Risque régression | Statut 2026-07-04 |
|---|---------|---------------|----------|--------|-------------------|-------------------|
| 1 | `HirParameter::self_param` ment sur `ty` (`User` par valeur vs `HeapOwned` réel) — doc-code drift + footgun mémoire latent | `axle_hir/.../binding.rs:65-74` ; override `builder.rs:226-242` | S3 | Faible | Très faible | **RÉSOLU** — SSOT `self_ptr` (binding.rs:116-121, `afe0ed52`) + doc corrigée |
| 2 | `preregister_signatures` : self au mauvais type + arité fausse des `static fn` (pas de check `is_static`) | `passes/preregister_signatures.rs:71-73, 138-177` | S3 | Faible | Très faible (slot réécrit en passe 3) | **RÉSOLU** (arité, l.166) ; type provisoire = ouvert par décision documentée, bénin |
| 3 | Zéro test unitaire pour `convert_method` / `convert_constructor` / `convert_destructor` / `extract_link_name` (incl. chemins d'erreur) | `function/mod.rs:106-211, 47-63` | S3 | Moyen | Nul (tests purs) | **RÉSOLU** — 11 tests (mod.rs:458-582) |
| 4 | `@link_name` malformé avalé silencieusement (retombe sur mangling standard, aucun diagnostic) | `function/mod.rs:47-63, 83` | S4 | Faible | Faible (ajoute un diagnostic) | **RÉSOLU** — `LinkName::Malformed` → `malformed_link_name` (mod.rs:41-51, 104-111) |

**Priorité recommandée** : Finding 1 (corrige la racine, désamorce le risque mémoire et fait disparaître la moitié du Finding 2) → Finding 3 (verrouille la forme pointeur du self par un test, ce qui transforme 1 et 2 en invariants gardés) → Finding 2 (alignement arité static) → Finding 4 (durcissement diagnostic, optionnel sous contrainte iso-sémantique stricte).
