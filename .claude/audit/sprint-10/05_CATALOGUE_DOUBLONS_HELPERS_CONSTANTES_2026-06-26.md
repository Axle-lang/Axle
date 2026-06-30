# 05 — Catalogue des doublons → helpers, classes d'état, constantes

> **Date** : 26 juin 2026 · **Sprint** : sprint-10
> **Objet** : recenser, sourcés `fichier:ligne`, les motifs dupliqués que le moteur élimine ; nommer le helper / la classe / la constante qui les remplace ; lister la centralisation des chaînes hardcodées. **Aucun doublon n'est éliminé « à l'aveugle »** — chaque ligne ci-dessous renvoie au site réel.

---

## Table des matières

1. Doublons de **reconnaissance d'annotation** → table + helpers
2. Doublons d'**accès par champ** (faits compilateur) → `AttrSet::has/get`
3. Doublons de **propagation de hint** (VectorizeHint ×16) → un seul `AttrSet`
4. Doublons de **bookkeeping** (AnalysesRun ×29) → registre `requires`
5. **Classes porteuses d'état** à introduire
6. **Constantes & erreurs** à centraliser (`attr_names.rs`, `attr_errors.rs`)
7. Nouveaux **watchdogs** garants de non-régression

---

## 1. Doublons de reconnaissance d'annotation → table + helpers

### Constat

Trois façons distinctes de « reconnaître un nom d'annotation » coexistent :

| Site | Forme | Source |
|---|---|---|
| `@derive` | table `DERIVABLES` + dispatch | `axle_parser/.../derive/mod.rs:39` |
| `@link_name` | `if a.name != "link_name"` (string-match) | `axle_sema/.../function/mod.rs:63` |
| `@vectorize`/`@unroll` | match sur tokens dans le parser de slot boucle | `axle_parser/.../statements/loops.rs` |

### Remplacement

Une **unique** table `BUILTIN_ATTRS` (généralisation de `DERIVABLES`) + le helper de résolution :

```rust
// axle_sema/src/attr/registry.rs
impl AttrRegistry { pub fn resolve_name(&self, name: &str) -> Option<AttrId> { self.by_name.get(name).copied() } }
```

Tous les sites de reconnaissance appellent `resolve_name`. Plus aucun `if a.name == "..."`.

**Gain** : −3 grammaires de reconnaissance → 1 ; le nom n'est plus un littéral local mais une entrée
de table.

---

## 2. Doublons d'accès par champ → `AttrSet::has/get`

### Constat

Chaque fait compilateur se lit par un champ dédié, dispersant le même motif `if f.<flag>` /
`match f.<enum>` à travers codegen :

| Lecture | Site exemple |
|---|---|
| `matches!(f.inline_hint, InlineHint::Always)` | `axle_codegen/.../optimization/attrs/inline_hint.rs:25` |
| `f.link_name` (Option, lue à plusieurs endroits) | `axle_sema/.../pipeline/orchestrate.rs` (stamp), codegen declare |
| `l.vectorize` (Option lue en codegen loop) | `axle_codegen/.../loops/metadata.rs` |

### Remplacement

Deux helpers, un seul motif d'accès :

```rust
// axle_attr/src/attr.rs
impl AttrSet {
    pub fn has(&self, id: AttrId) -> bool;            // remplace tous les `if f.<bool_flag>`
    pub fn get(&self, id: AttrId) -> Option<&Attr>;   // remplace tous les `f.<opt_field>` + lecture d'args
    pub fn require(&self, id: AttrId) -> Result<&Attr, AttrError>;
}
```

**Gain** : les ~15 champs-stamps de `HirFunction` (rapport 01 §3.1) deviennent des entrées d'un seul
`attrs: AttrSet`. Le motif d'accès est uniforme et testé une fois.

> Note de migration (rapport 06) : on **ne supprime pas** les champs en une fois. On ajoute `attrs`,
> on bascule un reader, on vérifie l'égalité, on supprime le champ. `has/get` est le helper cible.

---

## 3. Doublons de propagation de hint (VectorizeHint ×16) → un seul AttrSet

### Constat (mesuré)

`VectorizeHint` est copié manuellement à travers **16 fichiers** (rapport 01 §2.4) : AST→HIR→codegen,
chaque couche redéclarant le transport. C'est le doublon le plus visible : *un seul concept de hint
qui touche 16 fichiers*.

### Remplacement

Le hint **n'est plus un type transporté de couche en couche** : c'est un `Attr` dans l'`AttrSet` de
la boucle. La conversion en `VectorizeHint` (interne) ne survit qu'à la frontière codegen, via un
helper unique :

```rust
// axle_sema/src/attr/handlers/loop/vectorize.rs
impl Attr { pub(crate) fn to_vectorize_hint(&self) -> VectorizeHint { … } }   // 1 seul site de conversion
```

**Gain** : 16 fichiers touchant `VectorizeHint` → 2 (le handler `vectorize.rs` + le lecteur
`attr_emit/loop_attrs.rs`). Les couches AST/HIR ne portent plus qu'un `AttrSet` générique.

---

## 4. Doublons de bookkeeping (AnalysesRun ×29) → registre `requires`

### Constat (mesuré)

`AnalysesRun` (25 bits) est synchronisé sur **29 sites** (rapport 01 §3.2) : champ + bit + flip +
assert + readers. Ajouter une analyse = un changement répété mécaniquement.

### Remplacement

L'ordonnanceur `axle_sema_pass` (sprint-09) porte déjà l'« a tourné ? » et l'ordre. Un fait
compilateur devient un handler enregistré avec ses préconditions :

```rust
AttrSpec { name: names::COLD, handler: &ColdFnHandler, requires: &[names::PURITY] }
```

L'ordonnanceur vérifie le DAG des `requires` (topo-assert déjà présent côté `checks_run`). Plus de
bit manuel, plus d'assert dispersé.

**Gain** : 29 sites de synchronisation → 1 table de specs ; l'ordre « must run after X » (prose,
rapport 01 §3.3) devient une donnée vérifiée.

---

## 5. Classes porteuses d'état à introduire

La consigne demande explicitement « certaines notions méritent une classe (états dans le self,
appels chaînés) ». Deux classes portent l'état du moteur :

```rust
// (1) AttrResolver — porte registry + errors + ctx ; appels chaînés de résolution
pub struct AttrResolver<'a> { registry: &'a AttrRegistry, errors: &'a mut Vec<SemanticError>, ctx: &'a mut LowerCtx }
//   usage : resolver.resolve(fn_anns, Fn); resolver.resolve(field_anns, Field);  ← plus de threading manuel

// (2) AttrRegistry — porte la table ; construction chaînée
let reg = AttrRegistry::builtin().with(extra_spec);   // au lieu d'un threading de HashMap nu
```

Ces classes remplacent le **threading manuel** de `(&mut program, &mut errors, &registry)` à chaque
appel — exactement le motif que le sprint-09 a appliqué à `Schedule`/`FnBuilder`.

| État aujourd'hui threadé à la main | Désormais dans `self` |
|---|---|
| `&registry` passé à chaque reconnaissance | `AttrResolver.registry` |
| `&mut errors` passé à chaque diag | `AttrResolver.errors` |
| `&mut ctx` (intern, ids) | `AttrResolver.ctx` |

---

## 6. Constantes & erreurs à centraliser

### 6.1 `attr_names.rs` — SSOT des noms (supprime les littéraux)

```rust
// axle_sema/src/attr/attr_names.rs — l'unique endroit où un nom d'annotation est une chaîne
pub const INLINE: &str    = "inline";
pub const COLD: &str      = "cold";
pub const LINK_NAME: &str = "link_name";   // ← remplace les 2 littéraux de function/mod.rs:63 et :407
pub const VECTORIZE: &str = "vectorize";
pub const UNROLL: &str    = "unroll";
pub const DERIVE: &str    = "derive";
```

Sites nettoyés (sourcés rapport 01) :
- `axle_sema/.../function/mod.rs:63` `"link_name"` → `attr_names::LINK_NAME`
- `axle_sema/.../function/mod.rs:407` `"link_name".into()` → `attr_names::LINK_NAME`
- parser slot-boucle : tokens `vectorize`/`unroll` → `attr_names::*`

### 6.2 `attr_errors.rs` — factories d'erreurs (modèle `SemanticError::*` existant)

```rust
// axle_sema/src/attr/attr_errors.rs
impl SemanticError {
    pub fn attr_illegal_target(name: &str, target: AttrTarget, span: Span) -> Self;   // I-1
    pub fn attr_missing_arg(name: &str, idx: usize, span: Span) -> Self;
    pub fn attr_too_many_args(name: &str, span: Span) -> Self;
    pub fn attr_bad_arg_type(name: &str, idx: usize, expected: &str, span: Span) -> Self;  // englobe malformed_link_name
    pub fn attr_unknown_ignored(name: &str, span: Span) -> Self;   // warning, formalise l'abandon muet
}
```

> `malformed_link_name` (existant, `error/msg/name.rs:128`) devient un **cas particulier** de
> `attr_bad_arg_type` — un seul motif de diagnostic pour toutes les annotations, plus de validation
> ad hoc par annotation. **Iso-sémantique** : on conserve le **même code `E0xxx`** pour `@link_name`
> malformé (mapping explicite dans le handler) afin que `compile_fail` reste identique.

### 6.3 Récapitulatif des constantes centralisées

| Catégorie | Avant | Après |
|---|---|---|
| Noms d'annotation | littéraux dispersés | `attr_names::*` |
| Masques de cibles | implicites par site | `TARGET_FN`, `TARGET_LOOP`, `TARGET_CLASS`, `TARGET_NATIVE_FN` (consts) |
| Messages d'erreur | `extract_link_name` + `malformed_link_name` | `attr_errors::attr_*` |
| Attributs LLVM | déjà centralisés (`ctx/attr/names.rs`) | **inchangés** (sains) |

---

## 7. Nouveaux watchdogs garants de non-régression

Sur le modèle des `tools/check_*.sh` existants (un invariant = un script) :

| Script | Invariant garanti |
|---|---|
| `check_no_attr_name_literal.sh` | aucun littéral de nom d'annotation hors `attr_names.rs` (modèle `check_no_inline_abi_symbol.sh`) |
| `check_no_reflect_table_without_use.sh` | aucune table runtime émise sans site de réflexion dynamique (rapport 04) |
| `check_attr_handler_one_file.sh` | un handler = un fichier sous `handlers/`, < 120 lignes (CONV-017) |
| `check_attrset_write_single_entry.sh` | seul `AttrResolver` appelle `AttrSet::push` (invariant §3 du rapport 03) |
| `check_no_field_attr_drop.sh` | tout site lowering de champ appelle `resolve(field.annotations, Field)` (ferme le manque C) |

---

## 8. Synthèse chiffrée des éliminations

```
  Grammaires de reconnaissance d'annotation   3  → 1   (table BUILTIN_ATTRS)
  Champs-stamps lus par champ dédié (codegen) ~15 → 1 motif (AttrSet::has/get)
  Fichiers touchant VectorizeHint             16  → 2   (handler + lecteur)
  Sites de synchro AnalysesRun                29  → 1   (table de specs + requires)
  Littéraux de nom d'annotation               ≥6  → 0   (attr_names.rs)
  Validations ad hoc par annotation           N   → 1   (check_target/arity/arg_types réutilisés)
  États illégaux I-1…I-5 (rapport 01 §5)       5  → 0   (fermés par AttrSchema)
```

---

*Fin du document 05. Suite : `06_PLAN_MIGRATION_INCREMENTALE_ISO_SEMANTIQUE_2026-06-26.md`.*
