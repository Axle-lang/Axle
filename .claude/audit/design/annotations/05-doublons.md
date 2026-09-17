# 05 — Catalogue des doublons → helpers, classes d'état, constantes

> **Catalogue d'origine** : 26 juin 2026 · **Re-vérifié le 9 août 2026.**
> Objet : recenser les motifs dupliqués que le moteur éliminerait, et nommer le helper,
> la classe ou la constante qui les remplace. Les numéros de ligne d'origine ont été
> retirés — ils ont tous glissé depuis, et un `fichier:ligne` faux situe moins bien qu'un
> chemin seul.
>
> **Un doublon a été retiré de ce catalogue** : le bookkeeping `AnalysesRun`, fermé
> depuis par une autre route (voir la note en fin de §3).

---

## Table des matières

1. Doublons de **reconnaissance d'annotation** → table + helpers
2. Doublons d'**accès par champ** (faits compilateur) → `AttrSet::has/get`
3. Doublons de **propagation de hint** (`VectorizeHint`) → un seul `AttrSet`
4. **Classes porteuses d'état** à introduire
5. **Constantes & erreurs** à centraliser (`attr_names.rs`, `attr_errors.rs`)
6. Nouveaux **watchdogs** garants de non-régression

---

## 1. Doublons de reconnaissance d'annotation → table + helpers

### Constat

Trois façons distinctes de « reconnaître un nom d'annotation » coexistent :

| Site | Forme | Source |
|---|---|---|
| `@derive` | table `DERIVABLES` + dispatch | `axle_parser/.../derive/mod.rs` |
| `@link_name` | `if a.name != "link_name"` (string-match) | `axle_sema/.../function/mod.rs` |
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
| `matches!(f.inline_hint, InlineHint::Always)` | `axle_codegen/.../optimization/attrs/inline_hint.rs` |
| `f.link_name` (Option, lue à plusieurs endroits) | `axle_sema/.../pipeline/front.rs` (`stamp_crate_symbols`), codegen declare |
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

**Gain** : les champs-stamps de `HirFunction` (rapport 01 §2) deviennent des entrées d'un seul
`attrs: AttrSet`. Le motif d'accès est uniforme et testé une fois.

> Note de migration (rapport 06) : on **ne supprime pas** les champs en une fois. On ajoute `attrs`,
> on bascule un reader, on vérifie l'égalité, on supprime le champ. `has/get` est le helper cible.

---

## 3. Doublons de propagation de hint (`VectorizeHint`) → un seul AttrSet

### Constat (mesuré)

`VectorizeHint` est copié manuellement à travers dix-neuf fichiers (`grep -rl VectorizeHint crates/`) :
AST→HIR→codegen, chaque couche redéclarant le transport. C'est le doublon le plus visible — un seul
concept de hint qui touche toute la hauteur du pipeline.

### Remplacement

Le hint **n'est plus un type transporté de couche en couche** : c'est un `Attr` dans l'`AttrSet` de
la boucle. La conversion en `VectorizeHint` (interne) ne survit qu'à la frontière codegen, via un
helper unique :

```rust
// axle_sema/src/attr/handlers/loop/vectorize.rs
impl Attr { pub(crate) fn to_vectorize_hint(&self) -> VectorizeHint { … } }   // 1 seul site de conversion
```

**Gain** : dix-neuf fichiers touchant `VectorizeHint` → 2 (le handler `vectorize.rs` + le lecteur
`attr_emit/loop_attrs.rs`). Les couches AST/HIR ne portent plus qu'un `AttrSet` générique.

---

> **Retiré de ce catalogue — le bookkeeping `AnalysesRun`.** La campagne comptait ce
> doublon parmi les plus gros : un bit, son flip, son assert et ses lecteurs à
> synchroniser à la main pour chaque analyse. Il est fermé depuis, par une autre route
> que le registre d'attributs : `hir_analyses/schedule.rs` est une table où chaque ligne
> déclare ses `requires` et le bit que son `on_ran` bascule, exécutée par le scheduler L0
> `axle_sema_kernel::pass::Pipeline`. L'ordre « must run after X » n'est plus de la prose
> commentée, c'est une donnée validée. **Le moteur d'annotations ne doit donc pas
> re-proposer un ordonnanceur** — il s'y branche.

---

## 4. Classes porteuses d'état à introduire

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
appel — exactement le motif que le kernel L0 applique déjà à `Pipeline` / `FnBuilder`.

| État aujourd'hui threadé à la main | Désormais dans `self` |
|---|---|
| `&registry` passé à chaque reconnaissance | `AttrResolver.registry` |
| `&mut errors` passé à chaque diag | `AttrResolver.errors` |
| `&mut ctx` (intern, ids) | `AttrResolver.ctx` |

---

## 5. Constantes & erreurs à centraliser

### 5.1 `attr_names.rs` — SSOT des noms (supprime les littéraux)

```rust
// axle_sema/src/attr/attr_names.rs — l'unique endroit où un nom d'annotation est une chaîne
pub const INLINE: &str    = "inline";
pub const COLD: &str      = "cold";
pub const LINK_NAME: &str = "link_name";   // ← remplace le littéral de function/mod.rs
pub const VECTORIZE: &str = "vectorize";
pub const UNROLL: &str    = "unroll";
pub const DERIVE: &str    = "derive";
```

Sites nettoyés (sourcés rapport 01) :
- le littéral `"link_name"` de `axle_sema/.../function/mod.rs` → `attr_names::LINK_NAME`
- parser slot-boucle : tokens `vectorize`/`unroll` → `attr_names::*`

### 5.2 `attr_errors.rs` — factories d'erreurs (modèle `SemanticError::*` existant)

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

> `malformed_link_name` (existant, `error/msg/name.rs`) devient un **cas particulier** de
> `attr_bad_arg_type` — un seul motif de diagnostic pour toutes les annotations, plus de validation
> ad hoc par annotation. **Iso-sémantique** : on conserve le **même code `E0xxx`** pour `@link_name`
> malformé (mapping explicite dans le handler) afin que `compile_fail` reste identique.

### 5.3 Récapitulatif des constantes centralisées

| Catégorie | Avant | Après |
|---|---|---|
| Noms d'annotation | littéraux dispersés | `attr_names::*` |
| Masques de cibles | implicites par site | `TARGET_FN`, `TARGET_LOOP`, `TARGET_CLASS`, `TARGET_NATIVE_FN` (consts) |
| Messages d'erreur | `extract_link_name` + `malformed_link_name` | `attr_errors::attr_*` |
| Attributs LLVM | centralisés dans `axle_codegen_kernel::attributes` (`AttrKind`) | **inchangés** (sains) |

---

## 6. Nouveaux watchdogs garants de non-régression

Sur le modèle des `tools/watchdogs/check_*.sh` existants (un invariant = un script) :

| Script | Invariant garanti |
|---|---|
| nom-d'annotation-littéral | aucun littéral de nom d'annotation hors `attr_names.rs`. **Une passe de lint**, pas un script : CONVENTIONS §11 tranche qu'une propriété du *code* est une règle `axle_internal_lint` — modèle `inline-symbol-literal`, qui a remplacé le `check_no_inline_abi_symbol.sh` que ce tableau citait |
| `check_no_reflect_table_without_use.sh` | aucune table runtime émise sans site de réflexion dynamique (rapport 04) |
| `check_attr_handler_one_file.sh` | un handler = un fichier sous `handlers/`, < 120 lignes (CONV-017) |
| `check_attrset_write_single_entry.sh` | seul `AttrResolver` appelle `AttrSet::push` (invariant §3 du rapport 03) |
| `check_no_field_attr_drop.sh` | tout site lowering de champ appelle `resolve(field.annotations, Field)` (ferme le manque C) |

---

## 7. Synthèse chiffrée des éliminations

```
  Grammaires de reconnaissance d'annotation   3  → 1   (table BUILTIN_ATTRS)
  Champs-stamps lus par champ dédié (codegen) ~15 → 1 motif (AttrSet::has/get)
  Fichiers touchant VectorizeHint             17  → 2   (handler + lecteur)
  Littéraux de nom d'annotation               ≥6  → 0   (attr_names.rs)
  Validations ad hoc par annotation           N   → 1   (check_target/arity/arg_types réutilisés)
  États illégaux I-1…I-5 (rapport 01 §4)       5  → 0   (fermés par AttrSchema)
```

---

*Fin du document 05. Suite : `06-migration.md`.*
