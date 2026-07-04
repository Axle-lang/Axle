# Bugs — Résolution scoped-path

**Date:** 2026-06-29
**Lens:** BUG HUNT — correction de la résolution de noms/chemins scopés en sema
(`Namespace::name`, variantes d'enum, accès de champ, résolution cross-module
d'enum, shadowing, ambiguïté, chemins qualifiés multi-segments). Axe : un
**mauvais symbole résolu → mauvais id → miscompilation silencieuse**. Périmètre
audité : `crates/axle_sema/src/hir_builder/expr/leaves/scoped_path.rs`,
`expr/access_grp/access.rs`, `hir_builder/tables.rs` (partie résolution), avec
les chemins amont `stdlib_class/synthesize_trait.rs::synthesize_enum`,
`stdlib_metadata/mod.rs::find_enum_any_module`,
`stdlib_class/type_ref.rs::resolve_user_type_ref`.

Consolidation only — aucune édition de code, aucun changement du contrat de
test. Citations `fichier:ligne` réelles ; hypothèses marquées `(à confirmer)`.

---

## Résumé

La résolution de `Namespace::name` (`scoped_path.rs`) est globalement défensive :
sur un échec elle renvoie un `HirExpr::Error` plutôt qu'une sentinelle
`TypeId(0)` (CONV-025 respecté), et l'invariant `id == index` du type-table
qu'elle exploite (`.get(ns_id.0)`) est bien préservé par `synthesize_enum` (qui
passe par `push_type`). Les tests inline couvrent le miss out-of-range, la
variante inconnue, et la variante payload sans args.

Mais le **chemin cross-module d'enum** porte deux défauts de correction réels :

1. **Ambiguïté silencieuse** — `find_enum_any_module` prend le **premier** module
   qui déclare un enum du nom demandé, sans détecter ni signaler la collision.
   Deux modules stdlib exposant un enum homonyme → résolution arbitraire vers le
   mauvais `TypeId` → mauvais discriminants → miscompilation. (SCOPED-01)
2. **Perte de payload** — l'export metadata d'un enum ne transporte **aucune
   information de champ** (`Vec<(String, i64)>`), et `synthesize_enum` reconstruit
   chaque variante avec `fields: Vec::new()`. Un enum stdlib cross-module à
   variante payload serait synthétisé comme tout-nullaire → la variante payload
   tombe sur un `ScopedPath` bare au lieu d'un `EnumCtor`. (SCOPED-03)

S'ajoutent : le rejet des chemins qualifiés multi-segments (`Module::Enum::Var`)
avec un diagnostic trompeur — qui rend l'ambiguïté de SCOPED-01
**non-contournable** par l'utilisateur (SCOPED-02), un type de résultat
probablement faux pour l'accès à une constante associée (SCOPED-04), et trois
points dans `access.rs` (cascade de diagnostic sur receiver `Error`, bypass de
visibilité des champs `base`/stdlib en build workspace, absence de remontée de
la chaîne d'héritage pour la résolution de champ).

Sévérités : 2 × S2 (risque de miscompilation), 4 × S3 (diagnostic / visibilité /
robustesse), 2 observations (CONV-001-adjacent + invariant load-bearing).

---

## Findings

### [SCOPED-01] (S2) Ambiguïté cross-module d'enum : premier module gagne, sans diagnostic

**Fichiers :**
- `crates/axle_sema/src/hir_builder/expr/leaves/scoped_path.rs:89-95` (`resolve_namespace` → fallback stdlib)
- `crates/axle_hir/src/stdlib_metadata/mod.rs:211-223` (`find_enum_any_module`)
- `crates/axle_sema/src/hir_builder/stdlib_class/synthesize_trait.rs:172` (consommation)

`resolve_namespace` (scoped_path.rs:78-98) tente d'abord
`ctx.naming.ids.lookup_type(ns_name)` (local puis base), puis sur un miss
appelle `find_enum_any_module(ns_name)` + `synthesize_enum`.
`find_enum_any_module` est une boucle linéaire :

```
for m in &self.modules {
    if let Some(t) = m.hir.types.iter().find(|t| t.name == name && Enum) {
        return Some((m.path.as_str(), t));   // premier match — point final
    }
}
```

Si deux modules stdlib déclarent un enum homonyme (p.ex. un `Mode` dans deux
sous-modules), c'est le **premier dans l'ordre d'itération de `self.modules`**
qui gagne, silencieusement. `synthesize_enum` matérialise alors CET enum-là, et
`scoped_path::check` lit ses variantes/discriminants. Si l'intention de
l'utilisateur visait l'autre `Mode`, on obtient :
- soit une variante « inconnue » faussement rejetée (`unknown_enum_variant`,
  scoped_path.rs:56-58) alors qu'elle existe dans l'enum visé,
- soit, pire, une variante homonyme présente dans les deux mais avec un
  **discriminant différent** → `EnumCtor`/`ScopedPath` portant le mauvais
  discriminant → **miscompilation silencieuse** (tag d'enum erroné à
  l'exécution).

C'est exactement le mode de panne de l'axe « mauvais symbole → mauvais id ». La
résolution dépend d'un ordre d'itération de modules non spécifié comme
sémantiquement signifiant — donc *ordering-dependent resolution*.

**Aggravant :** aucune voie de désambiguïsation côté utilisateur (cf. SCOPED-02).
**Recall mémoire** « stdlib self-build constraints » (résolution cross-module,
enums non-exportés) : ce finding est le pendant « enum exporté mais homonyme ».

**Fix proposé (consolidation, hors implémentation) :** documenter l'invariant
« noms d'enum stdlib globalement uniques » dans `type-resolution.md` +
`stdlib-class-synthesis.md`, et faire de `find_enum_any_module` un détecteur de
collision (retour `Err`/diagnostic `E0xxx ambiguous enum` si ≥2 modules
matchent) plutôt qu'un premier-gagne muet. À cadrer avec `@diagnostics` /
`@architect`. **(à confirmer : existe-t-il aujourd'hui deux enums stdlib
homonymes ? si non, le bug est latent mais le contrat reste non-écrit.)**

---

### [SCOPED-03] (S2) `synthesize_enum` perd le payload : variantes cross-module forcées tout-nullaires

**Fichiers :**
- `crates/axle_sema/src/hir_builder/stdlib_class/synthesize_trait.rs:164-197` (`synthesize_enum`)
- `crates/axle_hir/src/stdlib_metadata/mod.rs` — `HirTypeExportKind::Enum { backing, variants: Vec<(String, i64)> }`
- consommé par `scoped_path.rs:29-50` (`payload_enum_variant`)

L'export metadata d'un enum ne porte que `(nom_variante, discriminant)` — **pas
de champs**. `synthesize_enum` reconstruit donc systématiquement :

```
HirEnumVariant { name: vname.clone(), fields: Vec::new(), discriminant: *disc, span }
```

Conséquence dans `scoped_path::check` : `payload_enum_variant`
(scoped_path.rs:125-147) ne déclenche que si `variants.iter().any(|v|
!v.fields.is_empty())`. Pour un enum cross-module synthétisé, c'est **toujours
faux** → toute référence `EnumX::Variant` part sur la branche
`enum_name_if_missing_variant` (variante présente → pas d'erreur) puis tombe sur
le **`ScopedPath` bare** (scoped_path.rs:60-67), avec `HirType::User(ns_id)` et
aucun payload.

Si un enum stdlib possède réellement une variante payload, alors :
`StdEnum::PayloadVariant` lowerait en `ScopedPath` (tag nu) au lieu d'`EnumCtor`
construisant le `{ tag, storage }` — **codegen corrompu / miscompilation**, et
l'absence d'arité interdit même le diagnostic `enum_ctor_arity` (scoped_path.rs:32-39)
qui protège le chemin local.

C'est une **perte d'information au niveau du schéma metadata**, pas un bug local
de `scoped_path.rs` — mais c'est `scoped_path.rs` qui matérialise le HIR faux.

**Fix proposé :** soit le schéma `HirTypeExportKind::Enum` doit porter les champs
de variante (et `synthesize_enum` les relire), soit un invariant explicite
« enums stdlib payload-free » doit être posé et gardé par un watchdog/`build.rs`.
**(à confirmer : aucun enum stdlib n'a de variante payload aujourd'hui — le
schéma `Vec<(String, i64)>` suggère que c'est by-design, auquel cas SCOPED-03
est un garde-fou manquant plutôt qu'un bug actif. À trancher avec `@stdlib`.)**

---

### [SCOPED-02] (S3) Chemin qualifié multi-segments rejeté avec un diagnostic trompeur

**Fichier :** `crates/axle_sema/src/hir_builder/expr/leaves/scoped_path.rs:78-85`

`resolve_namespace` n'accepte que `ExpressionKind::Identifier` comme namespace :

```
let ExpressionKind::Identifier(ns_name) = &namespace.kind else {
    ctx.err(SemanticError::undefined_namespace("(complex expression)", namespace.span));
    return None;
};
```

Or l'AST autorise un `namespace` lui-même scopé : `Module::Color::Red` se parse
en `ScopedPath { namespace: ScopedPath { Identifier("Module"), "Color" }, "Red" }`
**(à confirmer la forme AST exacte — agent Explore : `axle_ast/src/expression/mod.rs`
~131-135)**. Toute forme `A::B::C` produit donc le diagnostic
`undefined_namespace("(complex expression)")` :

- **Message trompeur** : l'utilisateur a écrit un chemin module-qualifié
  parfaitement plausible et reçoit « espace de noms indéfini : (complex
  expression) » au lieu de « les chemins module-qualifiés ne sont pas (encore)
  supportés ». Viole l'esprit des règles diagnostics (jargon interne, ne pointe
  pas la vraie cause).
- **Couplage avec SCOPED-01** : le seul moyen naturel de désambiguïser deux
  enums homonymes serait justement `ModuleA::Mode::X` vs `ModuleB::Mode::X` —
  forme ici rejetée. L'ambiguïté de SCOPED-01 est donc **non-contournable**.

Pas une miscompilation (renvoie `Error`, pas de mauvais id), d'où S3 — mais le
diagnostic doit être spécifique. À router vers `@diagnostics`.

---

### [SCOPED-04] (S3, à confirmer) Type de résultat du `ScopedPath` bare faux pour une constante associée

**Fichier :** `crates/axle_sema/src/hir_builder/expr/leaves/scoped_path.rs:60-67`

Le doc-module (lignes 51-55) et le commentaire désignent le `ScopedPath` bare
comme servant aux « genuine non-enum namespaces (associated-constant access) ».
Or le nœud émis porte `HirType::User(ns_id)` :

```
ctx.make_expr(span, HirType::User(ns_id),
    HirExprKind::ScopedPath { namespace: ns_id, name: name.to_string() })
```

Pour une variante d'enum payload-free, `User(ns_id)` est correct (la valeur a le
type de l'enum). Mais pour un accès à une **constante associée** `Math::PI`, le
type de l'expression devrait être celui de la constante (`f64`), pas le type du
namespace (`Math`). `let x = Math::PI` typerait `x` comme `Math`. Si une passe
aval re-type le `ScopedPath` non-enum, le problème est neutralisé ; sinon c'est
un type erroné propagé. **(à confirmer : Axle supporte-t-il réellement les
constantes associées de classe via `::` ? si seuls les enums atteignent ce site
en pratique, le risque est nul ; sinon S2.)**

---

### [ACCESS-01] (S3) `field_access` ne garde pas contre un receiver `Error` → cascade de diagnostic

**Fichier :** `crates/axle_sema/src/hir_builder/expr/access_grp/access.rs:19-53`,
`151-176` (`resolve_field_or_error`)

Quand `object` a déjà échoué, `convert_expression` renvoie un receiver de type
`HirType::Error`. `field_access` ne teste pas ce cas : la garde Nullable
(access.rs:32) est fausse pour `Error`, puis `resolve_field_or_error` appelle
`receiver.ty.peel_class_id()` → `None` → émet
`field_not_found("(non-object type)")` (access.rs:157-163). On obtient donc un
**second** diagnostic en cascade sur une sous-expression déjà fautive.

À comparer avec `tuple_access` (access.rs:69-77) qui, lui, supprime
explicitement le diagnostic quand `base.ty` est `HirType::Error` :
« A prior error already produced `HirType::Error` — stay quiet there to avoid a
cascade ». L'incohérence est nette : `field_access` devrait porter la même garde
anti-cascade. S3 (qualité de diagnostic, pas de mauvais id).

---

### [ACCESS-02] (S3) Bypass de visibilité des champs `base`/stdlib en build workspace

**Fichier :** `crates/axle_sema/src/hir_builder/expr/access_grp/access.rs:184-216`
(`enforce_field_visibility` / `is_field_visible_here`),
`crates/axle_sema/src/hir_builder/tables.rs:288-290` (`contains_type_id`)

`is_field_visible_here` autorise un accès `Private`/`Protected` hors stdlib via
`ctx.naming.ids.contains_type_id(owner)` — « la classe est déclarée dans l'unité
de compilation courante ». Mais `contains_type_id` (tables.rs:288-290) teste
**`local` ET `base`** :

```
self.local.type_ids.contains(&id.0) || self.base.type_ids.contains(&id.0)
```

`base` = symboles stdlib/prelude, partagés et jamais vidés dans un build
workspace. Donc une classe **stdlib** y est enregistrée → `contains_type_id`
renvoie `true` → du code **utilisateur** peut lire un champ `Private` d'une
classe stdlib. En build single-crate `base` est vide → seuls les types
utilisateurs locaux matchent → comportement correct. La faille n'apparaît que
sur le chemin multi-crate.

Le commentaire (access.rs:200-202) reconnaît le caractère incomplet (« becomes a
real cross-module check once sema tracks multi-module state ») — c'est donc une
limitation connue, mais le finding reste : la sémantique de visibilité se durcit
faussement en workspace. **(à confirmer : le build workspace peuple-t-il
réellement `base` avec les classes stdlib portant des champs privés, ou les
champs stdlib sont-ils tous publics ?)** S3.

---

### [ACCESS-03] (S3, à confirmer) `lookup_field` ne remonte pas la chaîne d'héritage

**Fichier :** `crates/axle_sema/src/hir_builder/expr/access_grp/access.rs:218-229`

```
pub fn lookup_field(ctx, id, name) -> Option<(u32, HirType)> {
    let layout = ctx.naming.sigs.field_layouts.get(&id)?;   // exact id only
    layout.iter().enumerate().find(|(_, e)| e.name == name)...
}
```

`lookup_field` n'interroge que `field_layouts[id]` pour l'id exact du receiver,
**sans** remonter `HirProgram::base_chain`. Les méthodes, elles, walkent
explicitement la chaîne (`method_overloads` + base_chain, tables.rs:400-410). Si
`field_layouts` n'aplatit pas les champs hérités dans la sous-classe, alors
`child.inherited_field` échouerait en `field_not_found`. **(à confirmer : les
`field_layouts` sont-ils flattenés à l'enregistrement pour inclure les champs
des classes parentes ? L'OOP fonctionnant dans le corpus, c'est probable — mais
l'asymétrie méthodes-walk-chain / champs-id-exact mérite vérification.)** S3.

---

## Doublons

- **Visibilité cross-module (ACCESS-02)** : recoupe vraisemblablement des audits
  sprint-11 antérieurs touchant la visibilité / le modèle multi-module ; le
  commentaire du code lui-même flague l'incomplétude. Tagué ici sous l'angle
  *résolution* (la décision de visibilité conflate `local` et `base`), pas sous
  l'angle modèle de modules.
- **Cross-module enum (SCOPED-01/03)** : à rapprocher de la mémoire « stdlib
  self-build constraints » (résolution cross-module, enums non-exportés). La
  mémoire couvre l'enum *non-exporté* qui échoue ; ces findings couvrent l'enum
  *exporté* mais (1) homonyme ou (2) à payload — angles distincts, pas un
  doublon strict.
- **CONV-025 (`TypeId(0)`)** : volontairement NON re-signalé — `scoped_path.rs`
  et `access.rs` renvoient `HirExpr::Error` sur miss, conformément. Aucune
  sentinelle fuitée constatée. (Cohérent avec d'éventuels audits CONV-025
  antérieurs : rien à ajouter.)

---

## Synthèse priorisée

| # | Sév. | Fichier:ligne | Essence | Action / route |
|---|------|---------------|---------|----------------|
| SCOPED-01 | **S2** | `stdlib_metadata/mod.rs:211-223` + `scoped_path.rs:89-95` | Enum cross-module homonyme → premier module gagne, sans diag → mauvais discriminant → miscompile (ordering-dependent) | Détecter la collision (diag ambiguïté) + invariant noms uniques — `@architect`/`@diagnostics` |
| SCOPED-03 | **S2** | `synthesize_trait.rs:164-197` | `synthesize_enum` force `fields: Vec::new()` (schéma metadata sans payload) → variante payload cross-module → `ScopedPath` bare au lieu d'`EnumCtor` | Porter les champs dans l'export OU garde-fou « enums stdlib payload-free » — `@stdlib` |
| SCOPED-02 | S3 | `scoped_path.rs:78-85` | `Module::Enum::Var` rejeté en `undefined_namespace("(complex expression)")` ; diag trompeur ; bloque la désambiguïsation de SCOPED-01 | Message spécifique « chemin qualifié non supporté » — `@diagnostics` |
| ACCESS-02 | S3 | `access.rs:203-216` + `tables.rs:288-290` | `contains_type_id` matche `base` → accès champ privé stdlib autorisé au code user (workspace) | Vrai check cross-module quand sema suit les modules — `@coherence` |
| SCOPED-04 | S3 (à conf.) | `scoped_path.rs:60-67` | `ScopedPath` bare type = `User(ns_id)` — faux pour une constante associée | Confirmer support `::const` ; sinon stamper le type réel |
| ACCESS-01 | S3 | `access.rs:39-41,151-164` | Pas de garde anti-cascade sur receiver `Error` (asymétrie vs `tuple_access`) | Aligner sur la garde `HirType::Error` de `tuple_access` |
| ACCESS-03 | S3 (à conf.) | `access.rs:218-229` | `lookup_field` id-exact, pas de `base_chain` (asymétrie vs méthodes) | Confirmer aplatissement des layouts hérités |

**Observations (hors tableau, non-bloquantes) :**

- **OBS-01 (CONV-001-adjacent)** — `scoped_path.rs:60-67` : la variante d'enum
  payload-free émet un `ScopedPath { namespace, name }` *sans discriminant
  stampé*, alors que la branche `EnumCtor` (scoped_path.rs:43-48) **stampe** le
  discriminant. Codegen doit donc re-dériver le discriminant par lookup du nom
  dans la déf d'enum — sema connaît pourtant déjà ce discriminant
  (`payload_enum_variant` le calcule pour les enums payload). Asymétrie qui
  rouvre un mince canal de drift : à terme, stamper le discriminant sur le
  `ScopedPath` aussi. **(à confirmer côté codegen : comment `ScopedPath` résout
  son discriminant.)**
- **OBS-02 (invariant load-bearing)** — `scoped_path.rs:104-147`
  (`enum_name_if_missing_variant`, `payload_enum_variant`) lisent la déf d'enum
  via `ctx.program.types.get(ns_id.0 as usize)`, qui repose sur l'invariant
  `id == index`. **Confirmé sûr** : `synthesize_enum` passe par
  `ctx.program.push_type` (append → `TypeId(len)`), donc l'invariant tient même
  pour les enums cross-module synthétisés, et `.get` dégrade en `None` (pas de
  panic) hors borne — test `test_scoped_path_out_of_range_namespace_id_*` en
  garde. Aucun correctif requis ; noté car tout futur insert hors `push_type`
  casserait silencieusement ces deux helpers (mauvaise déf lue → mauvais
  discriminant).

**Verdict de la passe :** 2 S2 latents sur le chemin cross-module d'enum
(activables dès qu'un enum stdlib est homonyme ou porteur de payload), 4 S3 de
diagnostic/visibilité/robustesse, 2 observations. Le chemin de résolution
*local* (enum déclaré dans l'unité courante) est sain et bien testé ; la dette
est concentrée sur la synthèse cross-module stdlib et les chemins qualifiés.

---

## Statut 2026-07-04

Aucun de ces findings n'a été fixé cette passe. Sites vérifiés inchangés.

- **SCOPED-01 — ambiguïté cross-module d'enum (premier module gagne) → RÉSIDUEL/DIFFÉRÉ (gated).**
  `find_enum_any_module` (`crates/axle_hir/src/stdlib_metadata/mod.rs:211-223`) renvoie toujours le premier
  match sans détecter la collision. Latent tant qu'aucun enum stdlib n'est homonyme. Décision d'invariant +
  diagnostic d'ambiguïté à cadrer avec `@architect`/`@diagnostics`. Corps conservé.

- **SCOPED-03 — `synthesize_enum` perd le payload → RÉSIDUEL/DIFFÉRÉ (gated).**
  `crates/axle_sema/src/hir_builder/stdlib_class/synthesize_trait.rs:188` : `fields: Vec::new()` intact ; le
  schéma metadata `Enum { variants: Vec<(String, i64)> }` ne porte toujours pas de champ. Garde-fou
  « enums stdlib payload-free » vs portage des champs — à trancher avec `@stdlib`. Corps conservé.

- **SCOPED-02 — `Module::Enum::Var` rejeté avec diagnostic trompeur → RÉSIDUEL (diagnostic-quality).**
  `crates/axle_sema/src/hir_builder/expr/leaves/scoped_path.rs:80-81` : `undefined_namespace("(complex expression)")`
  inchangé. Message spécifique à router vers `@diagnostics`. Corps conservé.

- **SCOPED-04 — type du `ScopedPath` bare faux pour une constante associée → RÉSIDUEL (à confirmer).**
  Non traité ; dépend du support réel de `::const` côté surface. Corps conservé.

- **ACCESS-01 — pas de garde anti-cascade sur receiver `Error` → RÉSIDUEL (diagnostic-quality).**
  Non traité ; asymétrie vs `tuple_access` intacte. Corps conservé.

- **ACCESS-02 — bypass de visibilité champs stdlib en workspace → RÉSIDUEL (multi-module semantics).**
  `contains_type_id` conflate toujours `local` + `base`. Vrai check cross-module déféré jusqu'à ce que sema
  suive l'état multi-module (`@coherence`). Corps conservé.

- **ACCESS-03 — `lookup_field` ne remonte pas la base_chain → RÉSIDUEL (à confirmer).**
  Non traité ; asymétrie méthodes-walk-chain / champs-id-exact à vérifier. Corps conservé.

**Verdict refresh :** tous RÉSIDUELS/DIFFÉRÉS — 2 S2 latents gated (SCOPED-01/03, décisions
`@stdlib`/`@architect`), 5 S3 de diagnostic-quality ou multi-module semantics. Rien fixé cette passe.
Rapport conservé.
