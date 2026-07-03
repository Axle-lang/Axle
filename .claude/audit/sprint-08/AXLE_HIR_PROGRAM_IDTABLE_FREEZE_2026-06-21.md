# Audit — `axle_hir::program` : sûreté des indices, write-once des tables id, seeding TypeId

> **RE-VÉRIFICATION 2026-07-04 (HEAD ad2658d1)** — statut par finding après ~140 commits :
>
> | # | Finding | Statut 2026-07-04 | Preuve |
> |---|---------|-------------------|--------|
> | 1 | `globals` sans helper `push_global` | **RÉSOLU** | `program/mod.rs` (`pub fn push_global`, id minté depuis `globals.len()`, doc-comment explicite) ; `axle_sema/src/hir_builder/passes/preregister_ids.rs:293-295` route désormais par `ctx.program.push_global(…)` |
> | 2 | Aucun garde write-once sur les tables `HirProgram` | **PARTIELLEMENT RÉSOLU** (option a faite ce jour ; option b toujours ouverte) | Option (a) : `assert_well_formed` est appelé en fin de sema (`hir_builder/pipeline/orchestrate.rs:333`, sous `#[cfg(debug_assertions)]`), et la doc du struct `HirProgram` documente désormais le contrat write-once (paragraphe ajouté 2026-07-04, `program/mod.rs`). Option (b) — appel de `assert_well_formed` en tête de `compile_to_ir` côté codegen — **toujours absent** (grep `assert_well_formed` : aucun hit dans `axle_codegen`) ; hors périmètre `crates/axle_hir`, signalé |
> | 3 | Panique par indexation brute sans message d'invariant | **RÉSOLU** | `mod.rs` : `set_function` → `.get_mut(…).expect("set_function id must address a slot pre-reserved by push_function")`, `set_type` idem (`"pre-reserved by push_type"`) ; lecteurs `queries.rs` : `function`/`type_def`/`lambda`/`string` → `.get(…).expect("…always minted from this program's push_*")` |
> | 4 | `set_*` / `class_is_throwable` / `class_extends` / `class_implements` non testés | **RÉSOLU** (+ complément 2026-07-04) | `queries.rs` tests : `test_set_function_preserves_id_on_prereserved_slot`, `test_set_function_out_of_range_panics_with_invariant` (`#[should_panic(expected = "pre-reserved by push_function")]`), `test_set_type_overwrites_and_preserves_id`, `test_set_type_out_of_range_panics_with_invariant`, `test_class_is_throwable_walks_base_chain`, `test_class_extends_is_strict`, `test_class_implements_transitive_through_base_chain`. Le cas « transitif via `trait … extends …` » manquait encore → ajouté ce jour (`test_class_implements_transitive_through_trait_extends`) |
> | 5 | Doc `string_index` évoquant une désérialisation inexistante | **RÉSOLU** | `mod.rs` (champ `string_index`) : « Not part of any persisted form: `HirProgram` is never serialised; this index is purely an in-process dedup accelerator over `strings`. » — la reformulation proposée, mot pour mot dans l'esprit |
> | 6 | CONV-025 référence `axle_hir::program::initial_types` inexistant | **RÉSOLU** | CONV-025 (`CONVENTIONS.md:398-400`) décrit désormais le vrai mécanisme : ids mintés en ordre d'enregistrement par `HirProgram::push_type`, slot 0 = premier type pré-enregistré (`RegisterVisitor::take_type`) ; le header de `tools/check_no_typeid_zero.sh` est aligné. `initial_types` ne matche plus rien hors des rapports d'audit |
> | 7 | `format!` multi-ligne dans le harnais d'invariants debug | **NO-ACTION confirmé** | `invariants.rs` toujours `#![cfg(debug_assertions)]` (ligne 9), légitime — inchangé, à laisser tel quel |
>
> Fixes appliqués ce jour (périmètre `crates/axle_hir/`) : paragraphe « Write-once contract » sur la rustdoc du struct `HirProgram` (finding 2, option a) ; test `test_class_implements_transitive_through_trait_extends` (finding 4, résidu). Le texte d'origine ci-dessous est conservé tel quel.

---

**Thématique** : sûreté des indices (tables `functions` / `types` / `lambdas` / `globals` / `strings`), contrat write-once (CONV-027), newtypes d'identifiants (CONV-016), accesseurs panic-on-OOB.
**Sévérité dominante** : S3 (dette de convention / robustesse défensive). Aucun S1 mémoire dans le périmètre.
**Risque de régression d'une correction** : FAIBLE. Les corrections proposées sont additives (nouveau helper `push_global`, messages d'`.expect`, durcissement de doc) ; aucune ne change la disposition mémoire ni l'ordre des passes. Une seule touche un site de production (`preregister_ids.rs`) et reste iso-sémantique.

---

## Contexte du périmètre

Périmètre : `crates/axle_hir/src/program/` (`mod.rs`, `queries.rs`, `function.rs`, `binding.rs`, `type_def.rs`, `alloc_strategy.rs`, `invariants.rs`), avec relecture croisée de `ids.rs` et `indices.rs` (les newtypes et l'index dérivé en lecture seule).

**Constat de cadrage important sur l'énoncé.** L'énoncé cible `IdTable::freeze`, `initial_types` / seeding `TypeId(0)`, `assert` post-freeze. Ces trois mécanismes **ne vivent pas dans `axle_hir::program`** :

- `IdTable::freeze` est dans `axle_sema/src/hir_builder/tables.rs` (la table de noms→id de sema).
- le mirror codegen `ModuleCg::freeze` + l'assert post-freeze sont dans `axle_codegen/src/hir_codegen/ctx/program_codegen.rs:131-152` (`assert!(!self.frozen, …)`).
- `initial_types` / seeding `TypeId(0)` : **n'existe nulle part dans `axle_hir`**. Le grep `initial_types|TypeId::new\(0\)` ne renvoie, dans tout `axle_hir`, que des sites de test (`ids.rs:195`, `mod.rs:472`) et un site hors périmètre (`ty/tier.rs:115`). La doc `CONVENTIONS.md` (CONV-025) référence `axle_hir::program::initial_types` comme home du sentinelle `TypeId(0)` — **cette fonction n'existe pas** (voir Finding 6, divergence doc↔code).

Le `HirProgram` lui-même **n'a aucun mécanisme de freeze** : ce sont des `Vec` `pub` avec des helpers `push_*` / `set_*`. Le contrat write-once n'est appliqué ici **que par convention et par doc-comment**, contrairement à `ModuleCg` (codegen) et `IdTable` (sema) qui ont un `frozen: bool` + `assert!`. C'est l'axe principal de cet audit (Findings 2 et 3).

**Ce qui est SAIN (à ne pas « corriger »)** :

- **Aucun `unsafe`, aucun cast de pointeur, aucun GEP, aucun `as ptr`, aucune arithmétique d'adresse** dans tout le périmètre. C'est de la pure structure de données. La sûreté mémoire au sens pointeur n'est pas un sujet ici — la traque n°1 ne trouve rien, et c'est honnête de le dire.
- `base_chain` (`mod.rs:378-394`) et `interface_chain_reaches` (`queries.rs:255-271`) sont **correctement bornés** : `class_base` fait un lookup bounds-checké (`self.types.get(...)?`) donc un `TypeId` invalide termine la chaîne au lieu de paniquer, et la profondeur est capée par `MAX_INHERITANCE_DEPTH`. Le garde anti-cycle est en place. RAS.
- `intern_string` (`mod.rs:407-415`) maintient `string_index` et `strings` en lockstep correctement, déduplication O(1). RAS.
- `NodeIdAllocator` (`queries.rs:22-49`) : `fresh()` est le seul point de bump, le `+= 1` ne peut pas être oublié. Bien testé (`test_node_id_allocator_*`). RAS.
- `method_fn_id` (`queries.rs:194-213`) : comparaison de suffixe avec garde du `LLVM_SEP` byte, `debug_assert_eq!(sep.len(), 1)`, lookups `.get(...)` bounds-checkés, zéro alloc. Correct et testé (y compris le cas du faux suffixe « rea »). RAS.
- Les `Default` (alloc_strategy `LibcMalloc` / `RequireNonZero`, `SlotClass::Alloca`, `FpMode::Contract`, `InlineHint::None`) sont tous les **valeurs conservatrices** correctes. RAS.
- CONV-016 (newtypes) : **intégralement respecté**. Toutes les signatures du périmètre prennent `FunctionId` / `TypeId` / `LocalId` / `StringId` / `LambdaId` / `GlobalId` / `MethodId` ; aucun `u32` nu dans une signature publique (le `.0` n'est déballé qu'au dernier moment au site d'indexation). RAS.

---

## Findings

### Finding 1 — `globals` est la seule table id sans helper « invariant-maintaining » ; l'id est calculé inline dans une passe de production (S3)

**Le fait.** Cinq des six tables addressées par id ont un helper qui *calcule l'id à partir de `.len()` et le stampe* : `push_function` (`mod.rs:293`), `push_type` (`mod.rs:326`), `push_lambda` (`mod.rs:397`), `intern_string` (`mod.rs:407`). La table `globals` (`mod.rs:63`, addressée par `GlobalId` dont « la valeur numérique est l'index dans `globals` », cf. `type_def.rs:144`) **n'a aucun helper**. La seule écriture de production se fait à la main :

```rust
// axle_sema/src/hir_builder/passes/preregister_ids.rs:293-304
let id = axle_hir::GlobalId::new(
    u32::try_from(ctx.program.globals.len())
        .expect("global count exceeds u32 on this target"),
);
ctx.program.globals.push(axle_hir::HirGlobal { id, name: …, ty: …, init, span });
ctx.naming.ids.insert_global(v.name.clone(), id, ty);
```

**Pourquoi c'est un risque ou un bug.** L'invariant « `globals[gid.0].id == gid` » est exactement de la même nature que les invariants `functions[fid.0].id == fid` / `types[tid.0].0 == tid` documentés en gras dans `mod.rs:40-60`, et que le lecteur côté codegen suppose (`HirExprKind::Global` materialise `globals[id]`). Mais ici la logique « calculer l'id depuis `.len()` puis pousser » est *open-codée hors de `axle_hir`*, dans une passe sema. C'est précisément le pattern que les `push_*` existent pour encapsuler : un deuxième site de push (futur, ou en test) recopiera le calcul, et un `push` direct sans recalcul de l'id casse silencieusement le mapping id↔slot — le même mode de défaillance que `mod.rs:42-43` met en garde pour `functions`. C'est une asymétrie de l'API (CONV-018, 1 responsabilité = 1 home) et une SSOT manquante : le calcul de l'id global vit hors de son type.

**Correction / durcissement proposé (iso-sémantique).** Ajouter sur `HirProgram` le helper symétrique, à côté de `push_lambda` :

```rust
/// Add a top-level global and return its [`GlobalId`]. The id is the
/// index into `globals`, kept in lockstep here so no caller open-codes
/// the `GlobalId::new(globals.len())` computation (the failure mode of
/// a direct `globals.push` that forgets to recompute the id, shifting
/// the id↔slot mapping `HirExprKind::Global` reads).
pub fn push_global(&mut self, mut g: HirGlobal) -> GlobalId {
    let id = GlobalId::new(self.globals.len() as u32);
    g.id = id;
    self.globals.push(g);
    id
}
```

Le site `preregister_ids.rs` devient `let id = ctx.program.push_global(HirGlobal { id: GlobalId::default(), name, ty: ty.clone(), init, span });` puis `insert_global(name, id, ty)`. Résultat strictement identique (même id, même ordre), mais le calcul de l'id rapatrié dans son home. Le `u32::try_from(...).expect(...)` actuel est plus défensif que le `as u32` des autres `push_*` — pour rester iso avec la famille existante on garde `as u32` (les autres tables ont le même comportement), ou — mieux — on uniformise toute la famille sur `try_from` dans un finding séparé.

**Sévérité : S3.**

---

### Finding 2 — Aucun garde write-once (`freeze`) sur les tables de `HirProgram`, contrairement à `ModuleCg` et `IdTable` (S3, latent S2)

**Le fait.** `ModuleCg` (codegen) porte un `frozen: bool` et `declare_function` fait `assert!(!self.frozen, …)` (`program_codegen.rs:138-143`), gelé par `ModuleCg::freeze` au passage pass 2 → pass 3 ; la doc dit explicitement « Naming mirrors `IdTable::freeze` on the sema side » (`program_codegen.rs:149`). `IdTable` côté sema a le même mécanisme. **`HirProgram` n'a rien de tel.** Les champs `functions` / `types` / `lambdas` / `globals` / `strings` sont `pub` (justifié pour la lecture), et les seuls garde-fous contre une écriture tardive sont :

1. des doc-comments (`mod.rs:40-60`, `:62`, `:78-83`) — « pushing onto the field directly would shift the id↔slot mapping `axle_codegen::ProgramCodegen` relies on » ;
2. `assert_well_formed` (`invariants.rs:25`), **debug-only**, qui vérifie la densité *a posteriori* mais ne dit pas *quand* le push fautif a eu lieu.

**Pourquoi c'est un risque ou un bug.** Le `HirProgram` traverse, après lowering, une dizaine de passes d'analyse (`hir_analyses::*`) puis `inline_trivial` qui *pousse de nouvelles fonctions* (`inline_trivial/mod.rs` pousse via `push_function`, OK) — mais rien n'empêche structurellement une passe d'analyse, qui tient déjà `&mut program`, de faire `program.functions.push(...)` directement après qu'un index `FunctionId` ait été observé/distribué ailleurs. Le contrat est exactement le « write-once frozen between passes » que CONV-027 nomme, et le périmètre est le seul des trois (sema/HIR/codegen) à **ne pas le matérialiser**. La densité est re-vérifiée en debug par `assert_well_formed`, mais (a) c'est tardif — l'erreur a déjà décalé des ids — et (b) c'est `#[cfg(debug_assertions)]` donc absent en release. C'est un trou dans la défense en profondeur d'un compilateur où « un push tardif décale des indices déjà observés → corruption IR silencieuse » (CONV-027, rationale).

**Correction / durcissement proposé (iso-sémantique).** Deux options, par ordre de coût croissant ; la plus légère suffit à fermer l'écart de doc/contrat sans changer un octet de comportement :

- **(a) iso-sémantique pure** : aligner la prose. `assert_well_formed`/`validate_references` couvrent déjà la densité ; documenter sur `HirProgram` que le contrat write-once est porté par `assert_well_formed` (appelé en fin de `build_hir`) et que toute écriture passe par `push_*`/`set_*`. Ne ferme pas le trou release, mais supprime la divergence avec le commentaire de `ModuleCg` qui prétend être un « mirror » d'un mécanisme que le HIR n'a pas.
- **(b) durcissement réel, toujours iso-sémantique** : ajouter un `assert_well_formed` appelé en tête de `compile_to_ir` (codegen) — l'`invariants.rs:21-24` le suggère déjà littéralement (« could be called at the entry of `compile_to_ir` … without runtime cost in release builds »). Coût nul en release, capture le décalage au plus près de la consommation. C'est la fermeture la moins intrusive du trou actuel : on *vérifie* la densité à l'entrée codegen plutôt que d'ajouter un `frozen` flag mutateur (qui, lui, exigerait de tracer un point de gel et changerait la forme de l'API — à proscrire sous la contrainte zéro-feature).

Recommandation : (a) immédiat (doc), (b) si l'on veut réellement un filet release.

**Sévérité : S3** (latent S2 : la conséquence d'un push tardif non gardé serait une corruption d'IR, mais aucun chemin actuel ne le déclenche — les pushes de production passent tous par `push_*`).

---

### Finding 3 — `set_function` / `set_type` paniquent par indexation brute sans message d'invariant (S3, frôle CONV-022/023)

**Le fait.**

```rust
// mod.rs:320-323
pub fn set_function(&mut self, id: FunctionId, mut hf: HirFunction) {
    hf.id = id;
    self.functions[id.0 as usize] = hf;   // panic indexation brute si OOB
}
// mod.rs:336-338
pub fn set_type(&mut self, id: TypeId, def: HirTypeDef) {
    self.types[id.0 as usize] = (id, def);   // idem
}
```

Les accesseurs en lecture font de même : `function` (`queries.rs:55`), `type_def` (`queries.rs:92`), `lambda` (`queries.rs:96`), `string` (`queries.rs:101`).

**Pourquoi c'est un risque ou un bug.** CONV-023 bannit la famille panic en production, et CONV-022 ne tolère un panic *documenté* que via `.expect("<invariant>")` dont le message *est* l'invariant. Ici la panique est une indexation brute `vec[i]` : si l'index déborde, le message runtime est le générique `index out of bounds: the len is N but the index is M`, qui **ne dit pas** que l'invariant violé est « tout `id` provient d'un `push_*`/d'un slot pré-réservé ». La doc de `set_function` (`mod.rs:314-319`) *explique* l'invariant en prose mais le code ne le porte pas dans le message. C'est exactement le cas que CONV-022 vise : le message doit documenter *pourquoi* le cas est inatteignable.

Note de calibrage : `set_function`/`set_type` n'ont **aucun appelant de production** dans le grep actuel (seuls `function`/`type_def` sont consommés massivement) ; les mutateurs sont des points d'API pré-réservés (« fill in the body of a function whose slot was pre-reserved by RegisterVisitor »). Le risque est donc latent, pas actif — d'où S3, pas S2.

**Correction / durcissement proposé (iso-sémantique).** Remplacer l'indexation brute par un `.get_mut(...).expect("<invariant>")` qui énonce l'invariant, sans changer le comportement nominal (même panique sur OOB, mais message porteur) :

```rust
pub fn set_function(&mut self, id: FunctionId, mut hf: HirFunction) {
    hf.id = id;
    *self.functions
        .get_mut(id.0 as usize)
        .expect("set_function id must address a slot pre-reserved by push_function")
        = hf;
}
```

Idem `set_type`. Pour les accesseurs en lecture (`function`/`type_def`/`lambda`/`string`), même traitement avec `.get(...).expect("…ids are always minted from this program…")` — ce qui aligne le code sur la doc déjà présente (`queries.rs:52-53` : « Panics on out-of-range ids because ids are always minted from the program itself »). Strictement iso : nominal inchangé, panique enrichie.

**Sévérité : S3.**

---

### Finding 4 — `set_function` / `set_type` ne sont pas testés (happy path ni cas d'erreur) — lacune CONV-032/033 (S3)

**Le fait.** Les modules de test couvrent `push_function`, `push_type`, `intern_string`, `function`, `class_base`, `resolve_method`, `method_fn_id`, `catch_closure`, `type_def_span`, et l'allocateur de node-id. **Aucun test** ne couvre `set_function`, `set_type`, `types_def_mut`, `push_lambda`, `add_stdlib_handle_class`, `add_stdlib_exception_class`, `class_is_throwable`, `class_extends`, `class_implements` ni le **cas d'erreur** (OOB) de quelque mutateur que ce soit.

**Pourquoi c'est un risque ou un bug.** CONV-033 : chaque unité testée couvre le chemin nominal *et* au moins un cas d'erreur. Les mutateurs « set » portent l'invariant id↔slot le plus sensible du fichier (overwrite préservant l'id) ; un refactor qui inverserait `hf.id = id` et l'overwrite, ou qui oublierait la ré-affectation de l'id, passerait inaperçu. De même `class_is_throwable` / `class_extends` / `class_implements` encodent la sémantique d'héritage que codegen consulte pour le dispatch d'exceptions — non testées dans ce crate.

**Correction / durcissement proposé (iso-sémantique).** Ajouter (additif, zéro impact runtime) :

- `test_set_function_preserves_id_on_prereserved_slot` : `push_function` un placeholder, `set_function` un corps, assert `function(id).name` et `function(id).id == id`.
- `test_set_type_overwrites_and_preserves_id`.
- `test_class_is_throwable_walks_base_chain` (vrai/faux selon que la chaîne atteint un `stdlib_exception_classes`).
- `test_class_extends_is_strict` (`class_extends(id, id) == false`).
- `test_class_implements_transitive_through_interface_extends`.
- Au moins un test « id hors borne → panique attendue » (`#[should_panic(expected = "…")]`) pour figer le message d'invariant du Finding 3.

**Sévérité : S3.**

---

### Finding 5 — Le doc-comment de `string_index` invoque une étape de désérialisation qui n'existe pas pour `HirProgram` (S4, doc obsolète)

**Le fait.** `mod.rs:66-70` :

> Reverse index `string bytes → StringId` … **Never serialised** — "re-derive from `strings` after deserialization" is trivial.

Or `HirProgram` ne dérive **pas** `Serialize`/`Deserialize` (seuls les types de `stdlib_metadata/types.rs` sont serde). Le grep `serde|Deserialize` sur `axle_hir/src` ne touche que `stdlib_metadata`. Il n'y a donc aucun chemin de (dé)sérialisation de `HirProgram` où ce « re-derive after deserialization » s'appliquerait.

**Pourquoi c'est un risque ou un bug.** CONV-029/031 : un commentaire doit décrire l'état courant, définitif et exact. Ici il décrit une étape (« after deserialization ») qui n'existe pas pour ce type — un lecteur (humain ou LLM) en déduit à tort que `HirProgram` est sérialisable et ira chercher un `#[serde(skip)]` absent. Inoffensif fonctionnellement, mais c'est une fausse piste dans la doc d'un champ privé sensible (le lockstep avec `strings`).

**Correction / durcissement proposé (iso-sémantique).** Reformuler en état courant : « Not part of any persisted form: `HirProgram` is never serialised; the index is purely an in-process dedup accelerator kept in lockstep with `strings` by `intern_string`. » Aucun code touché.

**Sévérité : S4.**

---

### Finding 6 — Divergence doc↔code : CONV-025 référence `axle_hir::program::initial_types` qui n'existe pas (S4, hors fichier mais dans le contrat du périmètre)

**Le fait.** `CONVENTIONS.md` CONV-025 :

> `TypeId(0)` is the "unresolved" sentinel reserved for type-table seeding (`axle_hir::program::initial_types`).

Le grep `initial_types` sur tout le repo ne renvoie **aucune définition** ; sur `axle_hir` il ne renvoie rien du tout. Le périmètre `program/` ne contient ni `initial_types` ni aucun seeding de `TypeId(0)`. Le seul `TypeId::new(0)` du crate est dans des tests (`ids.rs:195`, `mod.rs:472`) et un site hors périmètre (`ty/tier.rs:115`, qui mérite son propre regard mais relève d'un autre auditeur).

**Pourquoi c'est un risque ou un bug.** CONV-036 : « une référence de fichier pointe vers une cible existante ». Ici la constitution elle-même pointe vers un symbole inexistant. Pour un audit « sûreté des indices », c'est le maillon manquant : s'il n'y a pas de seeding `TypeId(0)`, alors le sentinelle « unresolved » est-il réellement réservé, ou un `push_type` peut-il légitimement émettre `TypeId(0)` comme premier type utilisateur ? **C'est le cas** : `push_type` sur un programme neuf renvoie `TypeId(0)` (test `push_type_assigns_id`, `mod.rs:464-474`). Donc dans `axle_hir`, `TypeId(0)` n'est *pas* un sentinelle réservé — il désigne le premier type. La réservation décrite par CONV-025 vit ailleurs (sema), pas ici.

**Correction / durcissement proposé (iso-sémantique).** Hors de ce fichier de code, mais à acter : corriger la référence CONV-025 vers le home réel du seeding (table de types sema), ou — si le sentinelle doit valoir au niveau HIR — documenter sur `TypeId` (`ids.rs:38-47`) le statut de `TypeId(0)`. À défaut, le lecteur croit à une garantie que `axle_hir` n'offre pas. Recommandation : **router ce point vers `@coherence`** (divergence doc↔code transverse), pas vers une édition unilatérale de `ids.rs`.

**Sévérité : S4.**

---

### Finding 7 — `assert_well_formed` reconstruit des `format!` multi-ligne dans le harnais d'invariants debug (S4, acceptable mais à noter)

**Le fait.** `invariants.rs` utilise des `assert_eq!`/`assert!` avec messages `format!`-isés multi-lignes (`:27-31`, `:54-56`, `:73-75`, `:165-171`). CONV-008 interdit le `format!` multi-ligne *au site d'un diagnostic utilisateur* (centralisé dans `error::msg::*`).

**Pourquoi ce n'est PAS un bug (calibrage).** Ce ne sont **pas** des diagnostics utilisateur : c'est un harnais d'invariants `#![cfg(debug_assertions)]` (`invariants.rs:9`), explicitement autorisé par CONV-023 (« A debug-only invariant harness may use `assert!` / `debug_assert!` ») et hors du champ de `check_no_format_in_diag.sh` (qui cible les sites `Err(...)`/`error::msg`). Le contenu des messages *est* l'invariant (densité des ids, fuite de `HirType::Error`), ce qui satisfait l'esprit de CONV-022. Je le mentionne uniquement pour qu'une « correction » zélée ne tente pas de les rapatrier dans `error::msg` — **ce serait une erreur** : un harnais debug ne doit pas dépendre du catalogue de diagnostics de production.

**Correction proposée : aucune.** Laisser tel quel. Mentionné pour éviter une refactorisation destructrice.

**Sévérité : S4 (informational, no-action).**

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | CONV | Sévérité | Action |
|---|---------|---------------|------|----------|--------|
| 1 | `globals` sans helper `push_global` ; id calculé inline en prod | `program/mod.rs:63`, `preregister_ids.rs:293-304` | CONV-018 / SSOT | **S3** | Ajouter `push_global`, router le site sema dessus |
| 2 | Aucun garde write-once (`freeze`) sur les tables `HirProgram`, contrairement à `ModuleCg`/`IdTable` | `program/mod.rs:38-60`, cf. `program_codegen.rs:131-152` | CONV-027 | **S3** (latent S2) | (a) aligner la doc ; (b) appeler `assert_well_formed` en tête de `compile_to_ir` |
| 3 | `set_function`/`set_type`/accesseurs paniquent par index brut sans message d'invariant | `program/mod.rs:322,337` ; `queries.rs:55,92,96,101` | CONV-022/023 | **S3** | `.get(_mut)().expect("<invariant>")` |
| 4 | `set_*`, `class_is_throwable`, `class_extends`, `class_implements` non testés (ni cas OOB) | `program/mod.rs`, `queries.rs` | CONV-032/033 | **S3** | Ajouter tests nominal + `#[should_panic]` |
| 5 | Doc `string_index` évoque une désérialisation inexistante pour `HirProgram` | `program/mod.rs:66-70` | CONV-029/031 | **S4** | Reformuler en état courant |
| 6 | CONV-025 référence `axle_hir::program::initial_types` inexistant ; `TypeId(0)` n'est pas réservé côté HIR | `CONVENTIONS.md` CONV-025 ; `program/mod.rs:464-474` | CONV-036 | **S4** | Router vers `@coherence` |
| 7 | `format!` multi-ligne dans le harnais d'invariants debug | `program/invariants.rs:27,54,73,165` | — | **S4** | Aucune (légitime, ne pas « corriger ») |

**Conclusion.** Le périmètre est **sûr en mémoire** (zéro `unsafe`, zéro pointeur, zéro GEP, bornage correct des walks d'héritage). Aucun double-free / UAF / OOB exploitable. Les findings sont de la **dette défensive et de cohérence d'API** : la table `globals` est la brebis galeuse de l'API id (pas de helper, calcul d'id en prod hors crate — Finding 1, le plus actionnable), et le contrat write-once que sema et codegen matérialisent par un `freeze` n'a au niveau HIR qu'une garantie *documentaire* + un `assert_well_formed` debug-only (Finding 2). Les paniques par indexation brute sont conformes en intention mais devraient porter leur invariant dans le message (Finding 3). Tout est corrigeable de façon strictement iso-sémantique.
