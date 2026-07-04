# Bugs — Monomorphisation générique

**Date:** 2026-06-29
**Lens:** Bug hunt sur la correction du remapping d'ids et de la substitution de corps lors de la monomorphisation des classes génériques stdlib (`HashMap<K,V>` / `HashSet<T>` / `ArrayList<T>`). Cible : le `StringId` laissé non-mappé (id valide-mais-faux → miscompile silencieux), tout autre id non remappé (`FunctionId`/`TypeId`/`MethodId`), les collisions d'ids entre instanciations, la substitution de génériques imbriqués, la récursion/terminaison, et le keying du cache par args. Corruption mémoire visée : mauvais `MethodId`/`origin` → GEP/vtable corrompu.

Périmètre lu intégralement :
`crates/axle_sema/src/hir_builder/stdlib_class/instantiate/{mod,body_subst,subst,method_clone,queries,bounds}.rs`,
`stdlib_class/{body_remap,generic_template,register_methods}.rs`.
Vérifs croisées : `crates/axle_codegen/src/hir_codegen/ctx/resolve.rs` (résolution `MethodId`→`FunctionId`), `crates/axle_codegen/src/hir_codegen/expr/calls.rs` (dispatch `Method`), `crates/axle_stdlib/build_modules/generic_body_refs.rs` + `metadata.rs` (collecteur build-side, miroir read-only).

---

## Résumé

L'architecture est globalement **saine et défensive** : matches exhaustifs (no `_`) côté remapper ET collecteur en lockstep (CONV-003/028), garde RAII de profondeur (`DepthGuard` + `MAX_INSTANTIATE_DEPTH`) qui termine la récursion sur args génériques imbriqués, cache par args concrets (full monomorphisation, `ArrayList<File>` ≠ `ArrayList<Socket>`), `debug_assert` sur l'index `TypeParam`, `peel_class_id` partagé entre `mono_dimension_in` et `bounds`. Aucun `.unwrap()`/`panic!`/`TypeId::new(0)`/`Span::dummy()` en prod dans le périmètre (CONV-021/023/024/025 OK ; `Span::dummy()` uniquement dans les `#[cfg(test)]`).

La faille structurelle récurrente est un **pattern de "fallback identité silencieux"** sur tous les chemins de remapping d'id : quand un id n'est pas trouvé dans la map de remap (ou est *droppé* d'une map à la construction), l'id **build-relatif du stdlib est laissé tel quel**. Comme les programmes HIR stdlib-build et user sont deux espaces d'ids indépendants, un id stdlib qui fuite dans le programme user **alias un id user valide-mais-faux** → call/GEP/vtable corrompu **sans diagnostic**. C'est exactement la classe de bug visée par le lens. Aujourd'hui la plupart de ces chemins sont *inatteignables* (les collections n'appellent que leurs propres méthodes + builtins, et le collecteur est exhaustif), mais le design encode une miscompilation silencieuse au lieu d'un échec bruyant en cas de drift.

Le finding le plus net (**B1**) est une divergence d'invariant entre le chemin de **synthèse** (template) et le chemin d'**instanciation** : la synthèse corrige les slots de méthode *par nom* (robuste aux trous), l'instanciation compacte silencieusement le `Vec` de méthodes via `filter_map` (fragile aux trous) — un clone de méthode raté décale tous les `MethodId` suivants.

Comptage : **2 S2**, **3 S3**, **2 INFO/à confirmer**.

---

## Findings

### B1 — [S2] `filter_map` à l'instanciation compacte le `Vec` de méthodes → décalage de `MethodId` → mis-dispatch / corruption ABI

**Fichier :** `instantiate/mod.rs:343-353` (construction de `instance_methods`), corroboré par `crates/axle_codegen/src/hir_codegen/ctx/resolve.rs:113-116`.

```rust
// instantiate/mod.rs
let instance_methods: Vec<axle_hir::FunctionId> = template_methods
    .iter()
    .filter_map(|&fid| {
        let new_fid = clone_method_for_instance(ctx, fid, &inst)?;  // None → DROP silencieux
        fid_map.insert(fid, new_fid);
        Some(new_fid)
    })
    .collect();
if let Some(HirTypeDef::Class { methods: slot, .. }) = ctx.program.types_def_mut(instance_id) {
    *slot = instance_methods;
}
```

Côté codegen, `MethodId` est un **index direct** dans le `Vec methods` de la classe :

```rust
// resolve.rs:113
let fn_id = methods.get(method.0 as usize).copied()
    .ok_or_else(|| internal_err(msg::method_out_of_range(method, class)))?;
```

`body_subst::BodySubstituter::visit_call_target` retarge `Method{class}` (template→instance) mais **ne touche pas le slot `method`** : il s'appuie sur l'invariant « `instance_methods[i]` = clone de `template_methods[i]` ». Or `filter_map` **dropper** un clone raté (`clone_method_for_instance` renvoie `None`) décale tous les indices suivants. Un appel interne `this.helper()` d'une autre méthode, dont le `MethodId` a été figé au temps template, résout alors :
- soit vers une **autre méthode** (mauvaise signature → mismatch d'arité/ABI à l'appel LLVM → corruption mémoire / segfault),
- soit hors borne → `internal_err` (échec bruyant, moins grave).

**Contraste révélateur** : le chemin de synthèse (`register_methods.rs:32-80` + `generic_template::remap_template_method_slots`) gère exactement le même risque de trou (`continue` sur métadonnée manquante) **par re-mapping par nom** (`name_to_slot` via `export.method_slots`). L'instanciation n'a **pas** ce filet : elle compacte sans correction par nom. Asymétrie d'invariant entre deux chemins qui produisent tous deux des `Method{}` slots lus par codegen.

À noter : `rebuild_method_table` (mod.rs:401-433) reconstruit la *table* de dispatch via `fid_map` par nom — donc la table reste correcte malgré un trou, **mais** les `MethodId` bakés dans les corps indexent le `Vec` (resolve.rs), pas la table → table et `Vec` divergent sous trou. Modes de défaillance mixtes.

**Atteignabilité (à confirmer)** : `clone_method_for_instance` renvoie `None` si (a) `template_fid` hors borne (improbable, vient des propres méthodes de la classe), ou (b) chemin stdlib natif `mangle_generic_method(...).ok()?` échoue. Les corps pure-Axle (`ArrayList`/`HashMap`) prennent le chemin `rebrand_user_class_symbol` qui ne peut **pas** échouer (renvoie toujours `String`) → pas de trou aujourd'hui. Le combo dangereux exige une classe **mixte** (méthodes natives au mangle faillible + corps portés référençant des slots). Latent mais le design encode la corruption silencieuse.

**FIX :** collecter dans un `Result`/`Option<Vec<_>>` et **abandonner toute l'instanciation** (push d'un `SemanticError` interne + `HirType::Error`) dès qu'un clone échoue, plutôt que compacter. Alternative : conserver le slot en y plaçant un `FunctionId` "poison" qui fait échouer bruyamment, pour préserver l'alignement d'index. Ne jamais laisser un `filter_map` décaler une table indexée par position.

---

### B2 — [S2] `FunctionId` non remappé laissé en identité (free-fn / `base_ctor` / `CoroCreate.resume`)

**Fichiers :** `generic_template.rs:149-157` (`build_fn_map`), `body_remap.rs:54-58` (`map_fid`), sites `body_remap.rs:215-217` (`SuperCall.base_ctor`), `:142-145` (`CoroCreate.resume`).

```rust
// build_fn_map : insère SEULEMENT si la résolution réussit
for (stdlib_fid, qname) in &refs.fns {
    if let Some(uid) = ctx.naming.ids.lookup_function(qname) {
        map.insert(FunctionId::new(*stdlib_fid), uid);
    }   // sinon : entrée DROPPÉE silencieusement
}

// map_fid : laisse l'id stdlib si absent de la map
fn map_fid(&self, id: &mut FunctionId) {
    if let Some(m) = self.fn_map.get(id) { *id = *m; }  // sinon : identité → fuite
}
```

Si un corps générique appelle une **fonction libre** stdlib dont le `qname` n'est pas (encore) enregistré dans `naming.ids.functions_by_name` au moment de la synthèse, son entrée est droppée de `fn_map`, puis `map_fid` laisse le `FunctionId` **build-relatif du stdlib** dans le programme user. Cet id indexe alors une **fonction user différente** (`HirCallTarget::Function` → `resolve_function(*id)` → `calls.rs:49`) → appel de la mauvaise fonction avec signature incompatible → corruption. Identique pour `SuperCall.base_ctor` (ctor de base d'une classe générique avec héritage) et `CoroCreate.resume` (générique async). Le collecteur build-side note bien ces sites (`generic_body_refs.rs:104-108,174-177,261-263`), donc les **noms** sont dans `refs.fns` ; la fuite vient de l'**échec de re-résolution côté user**, que le lockstep du collecteur ne couvre pas.

**Atteignabilité :** doc `mod.rs` + `build_fn_map` : « Empty for the current collections (they call only their own methods + compiler builtins) ». Inatteignable aujourd'hui, latent pour toute future classe générique appelant une free-fn stdlib, ou avec héritage/async (memory : enum+async crashent déjà codegen/runtime).

**FIX :** sur `qname`/`fid` non résolu dans `build_fn_map`, pousser un `SemanticError` interne (drift métadonnée) au lieu de dropper ; et faire de `map_fid` un échec bruyant (renvoyer/propager une erreur) plutôt qu'une identité, par symétrie avec le guard `unportable` du collecteur (`generic_body_refs.rs:182-183`).

---

### B3 — [S3] `TypeId` non remappé laissé en identité (`build_type_map` drop + `map_tid` `unwrap_or(id)`)

**Fichiers :** `generic_template.rs:120-142` (`build_type_map`), `body_remap.rs:44-46` (`map_tid`).

```rust
// build_type_map : nom irrésolu → entrée absente de la map
let user_id = if name == class_name { Some(class_id) }
    else { ctx.naming.ids.lookup_type(name).or_else(|| synthesize(ctx, name, span)) };
if let Some(uid) = user_id { map.insert(TypeId::new(*stdlib_id), uid); }  // sinon droppé

// map_tid : identité si absent
fn map_tid(&self, id: TypeId) -> TypeId { self.type_map.get(&id).copied().unwrap_or(id) }
```

Le commentaire (`generic_template.rs:118-119`) affirme : *« its id stays identity, which a later analysis would surface rather than silently miscompiling »*. **Optimiste** : un `User(stdlib_id)` qui fuite et **collisionne** avec un `TypeId` user valide (très probable, les deux espaces sont denses et commencent bas) n'est pas surfacé — codegen lit la layout de la **mauvaise classe** (`class_defs.get(&class)` dans `resolve.rs:103-108`, ou `Field.origin` pour le GEP) → offsets faux → corruption mémoire **silencieuse**. Seul le cas « id hors borne » est surfacé par `internal_err`. Sites concernés : tous les `map_tid` de `body_remap.rs` (`Field.origin`, `HeapAlloc.ty`, `StructInit.ty`, `TypeCheck.against`, `EnumCtor.enum_ty`, `Method.class`, patterns `Struct.class_id`, `ArrayElementCleanup`, `Throw.thrown_class`, …).

**Atteignabilité :** un nom dans `refs.types` que ni `lookup_type` ni `synthesize` ne produit côté user (classe sœur stdlib retirée/renommée du métadata, drift de schéma). `synthesize` couvre le cas nominal ; latent sur drift.

**FIX :** échec bruyant sur nom irrésolu dans `build_type_map` (pousser un diagnostic de drift), et envisager que `map_tid` distingue « id absent de la map mais < nb de types user » (collision dangereuse) d'un id légitimement hors-table. Au minimum, corriger le commentaire trompeur (CONV-031/035).

---

### B4 — [S3] `StringLiteral` : fallback identité silencieux sur `StringId` (défense asymétrique)

**Fichier :** `body_remap.rs:124-128`.

```rust
HirExprKind::StringLiteral(sid) => {
    if let Some(mapped) = self.string_map.get(sid) {
        *sid = *mapped;
    }   // sinon : StringId build-relatif laissé → indexe la mauvaise entrée du string-table user
}
```

C'est le cas-type du lens : un `StringId` stdlib laissé tel quel indexe une chaîne **valide-mais-fausse** dans la table user (ex. message d'un `throw E("…")` → message arbitraire), ou hors borne. Aucune validation tardive ne rattrape un `StringId` : codegen lit directement la table. **Traitement asymétrique** : `build_string_map` (`generic_template.rs:164-171`) **intern systématiquement** chaque entrée de `refs.strings` (`intern_string` ne peut pas échouer) — donc tout `sid` présent dans `refs.strings` EST mappé. La fuite n'arrive que si le corps atteint un `StringLiteral` dont le `sid` n'est pas dans `refs.strings`, c.-à-d. un **désync collecteur/remapper**. Or les deux descendent via `HirVisit`/`HirVisitMut` et notent `StringLiteral` (collecteur `generic_body_refs.rs:162`), donc lockstep au compile-time. Severité réduite à S3 (gap de défense en profondeur) : sûr **uniquement** par le lockstep, alors que pour `TypeId` la doc invoque (à tort, cf. B3) une validation tardive — incohérence de stratégie.

**FIX :** rendre le `else` bruyant (propager une erreur interne) ; le collecteur fait déjà échouer le build sur id non-portable (`unportable`), le remapper devrait refléter la même posture côté user pour un `StringId` absent.

---

### B5 — [S3] Slot `MethodId` d'un appel `Method{}` inter-classes jamais remappé

**Fichiers :** `body_remap.rs:274-286` (`StdlibBodyRemapper::visit_call_target`), `generic_template.rs:187-233` (`MethodSlotRemapper` / `remap_template_method_slots`).

`StdlibBodyRemapper` remappe `Method{class}` (TypeId) mais **pas** le slot `method`. Le remapping de slot est délégué à `MethodSlotRemapper`, qui ne touche **que** `class == self.class` (la classe en cours de synthèse) :

```rust
// body_remap.rs:298-305
if let HirCallTarget::Method { class, method } = target {
    if *class == self.class {   // seulement la classe propre
        if let Some(Some(new_slot)) = self.slot_map.get(method.0 as usize) { *method = *new_slot; }
    }
}
```

Un appel `other.method()` vers une **autre classe** dans un corps générique porté garde donc le slot `MethodId` de l'**ordre de table build-side du stdlib** pour cette autre classe — jamais re-mappé sur l'ordre user. Si l'ordre des méthodes de cette classe diffère (ex. ctor filtré/appendu, métadonnée manquante sautée), mis-dispatch silencieux (resolve.rs:113 indexe par position). Doc reconnaît : « the bodies of the current collections call only their own methods » → latent.

**FIX :** étendre le remapping de slot par nom aux classes tierces (généraliser `MethodSlotRemapper` avec une map `(class, stdlib_slot)→user_slot`), ou interdire/diagnostiquer un `Method{class != self}` dans un corps générique porté tant que ce n'est pas supporté.

---

### B6 — [INFO/à confirmer] Cache génériques keyé sur `format!("{args:?}")` (Debug comme clé sémantique)

**Fichier :** `instantiate/mod.rs:61-63`, utilisé `:295`.

```rust
fn instantiation_key(args: &[HirType]) -> String { format!("{args:?}") }
```

La correction du cache (distinction `ArrayList<File>` vs `ArrayList<Socket>`) repose sur l'**injectivité du `Debug` dérivé de `HirType`** (qui imprime les `TypeId`). C'est vrai aujourd'hui (variantes structurellement distinctes → `Debug` distinct ; `User(TypeId(5))` ≠ `User(TypeId(6))`), donc **pas de collision** constatée. Mais utiliser `Debug` comme clé sémantique est fragile : un futur champ non-`Debug`-distinctif, ou une variante `HirType` dont le `Debug` omet un champ porteur, casserait silencieusement le keying (deux instances distinctes fusionneraient → mauvais `type_args` → corruption). Smell de robustesse, pas un bug actuel. **FIX préventif :** clé structurelle dédiée (`Hash`/`Eq` sur `HirType`, ou un encodage canonique explicite) plutôt que `Debug`.

---

### B7 — [INFO/à confirmer] Divergence doc↔code sur `link_name` du clone (CONV-035)

**Fichier :** `instantiate/method_clone.rs:97-109`, vs `.claude/docs/sema/lowering/stdlib-generic-monomorphisation.md` §4.

La doc affirme : *« `instantiate::method_clone` sets `link_name = None` on the user side »*. Le code **n'écrit pas `None`** : il lit/re-mangle `template_fn.link_name` (`new_link_name`). Cohérent **en pratique** car les méthodes pure-Axle portées ont `link_name = None` au build (héritée via `f.clone()` dans `metadata.rs:86-87`, `:114`), donc `new_link_name = None` → codegen **définit** localement (comportement voulu). Mais : (a) la doc décrit un comportement (`= None`) que le code n'impose pas — si une méthode générique portait un jour `@link_name`, le clone **re-déclarerait un symbole externe** au lieu de définir → undefined symbol au link (échec bruyant, pas silencieux) ; (b) drift doc/code à corriger (CONV-035). **FIX :** aligner la doc sur le code réel (« hérite/re-mangle le link_name du template, None pour les corps pure-Axle ») ou expliciter `link_name = None` dans le code pour le chemin corps-porté afin de matcher la doc.

---

## Doublons

- Les audits sprint-11 antérieurs couvrent `SEMA_STDLIB_CLASS_SYNTHESIS` (synthèse de classe à partir du métadata). Le présent rapport est le **lens plus profond sur le remapping d'ids / la substitution de corps** demandé explicitement, et ne re-couvre pas la synthèse de surface ; il met en évidence l'**asymétrie d'invariant** entre synthèse (remap par nom, robuste — `register_methods.rs` + `remap_template_method_slots`) et instanciation (compaction par position, fragile — B1), point non traité par l'audit synthèse.
- Recoupe la note mémoire « stdlib interface as polymorphic type » (5 points de contact sema/codegen, vtable match par nom FFI) : B5 (slot inter-classes) et B1 (slot intra-instance) sont les versions « slot indexé par position » du même invariant que le match-par-nom protège ailleurs.
- B2/B3/B4 sont **trois instances de la même famille** (« fallback identité silencieux sur id non remappé ») ; à traiter idéalement par une politique commune (échec bruyant sur id non résolu) plutôt que trois patches isolés.

---

## Synthèse priorisée

| # | Sév | Fichier:ligne | Essence | Atteignable aujourd'hui |
|---|-----|---------------|---------|--------------------------|
| **B1** | S2 | `instantiate/mod.rs:343-353` | `filter_map` compacte le `Vec` méthodes → décalage `MethodId` → mauvais call/ABI ; pas de filet par-nom (≠ synthèse) | Non (rebrand n'échoue pas), mais design corrompt en silence sur classe mixte |
| **B2** | S2 | `generic_template.rs:149-157` + `body_remap.rs:54-58` | `FunctionId` non résolu laissé identité → mauvaise fn (free-fn/`base_ctor`/`resume`) | Non (collections n'appellent que leurs méthodes) — latent |
| **B3** | S3 | `generic_template.rs:120-142` + `body_remap.rs:44-46` | `TypeId` non résolu laissé identité → mauvaise layout GEP/vtable ; commentaire « surfacé plus tard » trompeur | Non (synthesize couvre le nominal) — latent + doc à corriger |
| **B4** | S3 | `body_remap.rs:124-128` | `StringId` fallback identité silencieux ; défense asymétrique vs B3 | Non (lockstep collecteur) — gap défense-en-profondeur |
| **B5** | S3 | `body_remap.rs:274-286` + `generic_template.rs:187-233` | slot `Method{}` inter-classes jamais remappé par nom | Non (collections n'appellent que leurs méthodes) — latent |
| **B6** | INFO | `instantiate/mod.rs:61-63` | clé cache = `Debug` (injectivité non garantie structurellement) | Sûr aujourd'hui — robustesse |
| **B7** | INFO | `method_clone.rs:97-109` | doc dit `link_name=None`, code re-mangle le template (None en pratique) | Sûr aujourd'hui — drift doc (CONV-035) |

**Recommandation transverse (couvre B2/B3/B4) :** remplacer le pattern « fallback identité silencieux » (`unwrap_or(id)` / drop d'entrée non résolue / `if let Some` sans `else`) par un **échec bruyant** — propager un `SemanticError` interne dès qu'un id porté n'a pas de contrepartie user, en miroir du guard `unportable` déjà présent côté collecteur (`generic_body_refs.rs:182-183`). Un id stdlib qui fuit dans le programme user est, par construction des deux espaces d'ids indépendants, une miscompilation silencieuse — jamais une simple identité inoffensive.

**Priorité d'action :** B1 (asymétrie d'invariant, corruption mémoire la plus directe) → B2 (mauvais call target) → B3 (mauvaise layout) → B4/B5 → B6/B7.

---

## Statut 2026-07-04

Aucun de ces findings n'a été fixé cette passe — le durcissement « noisy-fail »
(remplacer le fallback identité silencieux par un échec bruyant) est **déféré**.
Sites vérifiés inchangés.

- **B1 — `filter_map` compacte le `Vec` de méthodes → RÉSIDUEL-latent INATTEIGNABLE.**
  `crates/axle_sema/src/hir_builder/stdlib_class/instantiate/mod.rs:368-369` : le `filter_map` +
  `clone_method_for_instance(...)?` (drop silencieux sur `None`) est tel quel. Inatteignable en Axle pur :
  les corps portés (`ArrayList`/`HashMap`) prennent `rebrand_user_class_symbol` qui ne peut pas échouer.
  Le combo dangereux (classe mixte natif-mangle-faillible + corps portés) n'existe pas. Corps conservé.

- **B2 — `FunctionId` non remappé laissé identité → RÉSIDUEL-latent INATTEIGNABLE.**
  `map_fid`/`build_fn_map` inchangés ; `fn_map` reste vide pour les collections actuelles (elles n'appellent
  que leurs propres méthodes + builtins). Latent pour toute future classe générique appelant une free-fn
  stdlib / avec héritage / async. Corps conservé.

- **B3 — `TypeId` non remappé laissé identité → RÉSIDUEL-latent INATTEIGNABLE.**
  `crates/axle_sema/src/hir_builder/stdlib_class/body_remap.rs:39` : `map_tid` = `…get(&id).copied().unwrap_or(id)`,
  fallback identité intact. `synthesize` couvre le cas nominal ; latent sur drift de schéma metadata. Le
  commentaire trompeur « surfacé plus tard » n'a pas été corrigé. Corps conservé.

- **B4 — `StringId` fallback identité silencieux → RÉSIDUEL-latent INATTEIGNABLE.**
  `body_remap.rs:42` : `map_sid` = `…get(&sid).copied().unwrap_or(sid)`, même pattern. Sûr uniquement par le
  lockstep collecteur/remapper (compile-time). Gap de défense-en-profondeur inchangé. Corps conservé.

- **B5 — slot `MethodId` inter-classes jamais remappé → RÉSIDUEL-latent INATTEIGNABLE.**
  `MethodSlotRemapper` ne touche toujours que `class == self.class`. Latent : les collections n'appellent
  que leurs propres méthodes. Corps conservé.

- **B6 — clé cache = `Debug` de `HirType` → INFO (robustesse).**
  `instantiation_key` (`instantiate/mod.rs:68`, utilisé `:303`) toujours `format!("{args:?}")`. Sûr aujourd'hui
  (injectivité du `Debug` dérivé), smell de robustesse. Non traité.

- **B7 — divergence doc↔code `link_name` → INFO (CONV-035).**
  Non traité cette passe. Corps conservé.

**Verdict refresh :** B1-B5 RÉSIDUELS-latents inatteignables (durcissement noisy-fail déféré), B6/B7 INFO.
La famille « fallback identité silencieux » reste encodée telle quelle. Rapport conservé.
