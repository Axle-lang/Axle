# 02 — Architecture cible : le moteur d'annotations unifié

> **Statut vérifié le 14 septembre 2026 : non construit.** Aucun de `axle_attr`,
> `AttrRegistry`, `AttrSet`, `AttrSchema`, `AttrHandler`, `AttrTarget` n'existe, et
> `axle_sema` n'a pas de sous-arbre `attr/`. Deux adresses ont bougé et sont
> corrigées dans le texte : la SSOT des attributs LLVM (§4) et le chemin du crate
> cible (§6). §8 décrit un risque qui s'est **réalisé** — voir la note sur
> `axle_lsp/src/completion/doc_tags.rs`.


> **Date** : 26 juin 2026 · **Sprint** : sprint-10
> **Objet** : la forme cible. Un crate de données L1 (`axle_attr`), un registre + des handlers en sema (L2), une émission en codegen (L3). Schémas ASCII avant/après, réorganisation des dossiers, conventions de nommage, intégration LSP. **Conçu pour être iso-sémantique** (rapport 06 séquence la migration).

---

## Table des matières

1. Vue d'ensemble en couches (L1/L2/L3)
2. `axle_attr` (L1) — le modèle de donnée
3. `axle_sema::attr` (L2) — registre, résolveur, handlers
4. `axle_codegen::attr_emit` (L3) — l'émission
5. Schéma avant / après (les 4 chemins → 1 pipeline)
6. Réorganisation des dossiers (arborescence cible)
7. Conventions de nommage (fichiers / types / fonctions / constantes)
8. Intégration LSP / vscode
9. Frontières de couches & dépendances (R-01…R-09)
10. Réponses point par point à la consigne « architecture de code souhaitée »

---

## 1. Vue d'ensemble en couches

```
  ┌─────────────────────────────────────────────────────────────────────────────────┐
  │ L1  axle_attr                  DONNÉE PURE — #![forbid(unsafe_code)]              │
  │     ─────────────────────────────────────────────────────────────────────       │
  │     AttrId(u32)        newtype, index dans le registre                            │
  │     AttrTarget         Fn | Method | StaticMethod | Ctor | Dtor | Class | Struct  │
  │                        | Field | Param | Loop | Enum | Trait | Global             │
  │     AttrArg            Int(i64) | Float(f64) | Bool | Char | Str(StringId)         │
  │                        | Ident(String) | Named{name, Box<AttrArg>}                │
  │     Attr              { id: AttrId, args: Vec<AttrArg>, span: Span }              │
  │     AttrSet           { attrs: Vec<Attr> }  ← le SAC porté par chaque nœud        │
  │     AttrSchema        { name, targets: AttrTargetMask, arity, reflectable, … }    │
  │     AttrError         cible illégale | arg manquant | arg de mauvais type | …     │
  │     (dépend uniquement de axle_common + axle_diagnostics)                          │
  └───────────────────────────────────────▲───────────────────────────────────────────┘
                                           │ «use»
  ┌───────────────────────────────────────┴───────────────────────────────────────────┐
  │ L2  axle_sema::attr            POLITIQUE — quelles annotations, qui les traite      │
  │     ─────────────────────────────────────────────────────────────────────────     │
  │     registry.rs   AttrRegistry  : SSOT nom→(AttrSchema, &dyn AttrHandler)          │
  │                                   construit une fois depuis BUILTIN_ATTRS          │
  │     resolve.rs    AttrResolver  : 1 passe  AST.annotations → AttrSet (validé)      │
  │                                   porte l'état (registry, errors, ctx)             │
  │     handler.rs    trait AttrHandler { validate · stamp · reflect }                 │
  │     handlers/     un fichier par annotation (built-in ET futur user)              │
  │       inline.rs cold.rs link_name.rs vectorize.rs unroll.rs derive.rs            │
  │       fp_mode.rs intrinsic.rs purity.rs … (migration B incrémentale, rapport 06)  │
  │     reflect/      requêtes compile-time fields_of · methods_of · attrs_of         │
  │     attr_names.rs constantes SSOT des noms ("link_name", "vectorize", …)          │
  │     attr_errors.rs factories SemanticError::attr_*                                 │
  └───────────────────────────────────────▲───────────────────────────────────────────┘
                                           │ «read» (jamais l'AST, jamais la forme HIR brute)
  ┌───────────────────────────────────────┴───────────────────────────────────────────┐
  │ L3  axle_codegen::attr_emit    TRANSCRIPTION — lit l'AttrSet stampé                │
  │     ─────────────────────────────────────────────────────────────────────────     │
  │     fn_attrs.rs   AttrSet(fn)    → attributs LLVM fonction (alwaysinline, cold…)   │
  │     loop_attrs.rs AttrSet(loop)  → !llvm.loop metadata                             │
  │     reflect_table.rs  table statique const, clé __type_id — ÉMISE SI USAGE RÉEL    │
  └─────────────────────────────────────────────────────────────────────────────────┘
```

> Le moteur **ne crée pas une nouvelle couche** : il habite L1 (donnée) / L2 (sema) / L3 (codegen)
> exactement comme le reste. Il se branche aussi, pour les faits compilateur, sur le kernel
> le scheduler L0 `axle_sema_kernel::pass::Pipeline`, en place depuis (un handler = une
> ligne de table, avec ses `requires`).

---

## 2. `axle_attr` (L1) — le modèle de donnée

### 2.1 Pourquoi un crate séparé (et pas un module dans `axle_hir`)

- **Pureté & réutilisabilité** : `axle_attr` ne mentionne ni AST ni HIR ; il pourrait servir un
  autre front-end. Il dépend de `axle_common` (`StringId`, IDs) et `axle_diagnostics` (`Span`) —
  rien d'autre. `#![forbid(unsafe_code)]` (consigne « aucune merde mémoire »).
- **Frontière nette** : `axle_hir` *importe* `axle_attr::AttrSet` et l'ajoute sur ses nœuds ;
  `axle_codegen` *lit* `AttrSet` ; `axle_sema` *écrit* `AttrSet`. Un seul type traverse les trois.

### 2.2 Le sac d'attributs `AttrSet`

```rust
/// Le sac typé d'attributs résolus porté par un nœud HIR annotable.
/// Vide par défaut → coût mémoire = un Vec vide (0 alloc) sur les nœuds non annotés.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct AttrSet { attrs: Vec<Attr> }

impl AttrSet {
    pub fn has(&self, id: AttrId) -> bool;                 // remplace les `f.is_inline`
    pub fn get(&self, id: AttrId) -> Option<&Attr>;        // remplace `f.link_name` (+ args)
    pub fn iter(&self) -> impl Iterator<Item = &Attr>;     // réflexion compile-time
    pub fn require(&self, id: AttrId) -> Result<&Attr, AttrError>;
    pub(crate) fn push(&mut self, attr: Attr);             // écriture réservée au resolver
}
```

> `AttrSet` est **`Default`** : un nœud sans annotation porte `Vec::new()` — zéro octet alloué, zéro
> coût. C'est la réponse à « sans alourdir le binaire / sans coût perf ».

### 2.3 Où l'`AttrSet` s'attache (changements HIR, additifs)

| Nœud HIR | Champ ajouté | Remplace à terme |
|---|---|---|
| `HirFunction` | `attrs: AttrSet` | `is_inline`, `inline_hint`, `fp_mode`, `intrinsic`, `link_name`, `cold`(via cold_fn)… |
| `HirField` | `attrs: AttrSet` | **(comble le manque C)** — support ORM |
| `HirTypeDef::{Class,Struct,Enum,Trait}` | `attrs: AttrSet` | **(comble le manque C)** — `@Entity`, `@derive` post-parse |
| `HirParameter` | `attrs: AttrSet` | param_abi_attrs (à terme) |
| `HirStmt` loops | `attrs: AttrSet` | `VectorizeHint` (×17 → 1) |

> **Additif, pas destructif.** En phase 1 (rapport 06) on *ajoute* `attrs` sans retirer les champs
> existants : les readers migrent un à un, watchdog en garde-fou. Les champs hardcodés disparaissent
> en phase finale, une fois tous les readers basculés.

---

## 3. `axle_sema::attr` (L2) — registre, résolveur, handlers

### 3.1 Le registre — SSOT, piloté par table (généralise `DERIVABLES`)

```rust
// attr_names.rs — SSOT des noms (plus aucun littéral ailleurs)
pub const INLINE: &str    = "inline";
pub const COLD: &str      = "cold";
pub const LINK_NAME: &str = "link_name";
pub const VECTORIZE: &str = "vectorize";
pub const UNROLL: &str    = "unroll";
pub const DERIVE: &str    = "derive";
// …

// registry.rs — la table built-in : ajouter une annotation = UNE ligne + UN fichier
const BUILTIN_ATTRS: &[AttrSpec] = &[
    AttrSpec { name: names::INLINE,    targets: TARGET_FN,        handler: &InlineHandler },
    AttrSpec { name: names::COLD,      targets: TARGET_FN,        handler: &ColdHandler },
    AttrSpec { name: names::LINK_NAME, targets: TARGET_NATIVE_FN, handler: &LinkNameHandler },
    AttrSpec { name: names::VECTORIZE, targets: TARGET_LOOP,      handler: &VectorizeHandler },
    AttrSpec { name: names::UNROLL,    targets: TARGET_LOOP,      handler: &UnrollHandler },
    AttrSpec { name: names::DERIVE,    targets: TARGET_CLASS,     handler: &DeriveHandler },
    // … faits compilateur migrés un à un (rapport 06)
];

pub struct AttrRegistry { by_name: HashMap<&'static str, AttrId>, schemas: Vec<AttrSchema> }
impl AttrRegistry {
    pub fn builtin() -> Self;                              // construit depuis BUILTIN_ATTRS
    pub fn register(&mut self, spec: AttrSpec) -> AttrId;  // API d'extension (user/plugin futur)
    pub fn resolve_name(&self, name: &str) -> Option<AttrId>;
    pub fn schema(&self, id: AttrId) -> &AttrSchema;
    pub fn handler(&self, id: AttrId) -> &dyn AttrHandler;
}
```

### 3.2 Le contrat d'un handler — un fichier, trois temps

```rust
// handler.rs
pub trait AttrHandler: Sync {
    /// 1. Valider la cible + les arguments. Erreur typée, jamais de panic.
    fn validate(&self, attr: &Attr, target: AttrTarget, cx: &mut ValidateCtx) -> Result<(), AttrError>;

    /// 2. Décider : transformer le HIR / stamper une décision lisible par codegen.
    ///    (= ce que faisaient les passes hir_analyses, désormais déclaré ici)
    fn stamp(&self, attr: &Attr, item: AttrItemMut, cx: &mut StampCtx) { /* défaut: no-op */ }

    /// 3. Réflexion : exposer ce que codegen doit mettre dans la table runtime (si reflectable).
    fn reflect(&self, attr: &Attr) -> Option<ReflectEntry> { None }     // défaut: pas runtime-visible
}
```

> Chaque annotation, **built-in ou utilisateur, suit le même contrat**. C'est la réponse directe à
> « le moteur doit héberger les annotations du compilateur (built-in), tout passe par le même
> mécanisme » et « API bien foutue pour créer de nouvelles annotations ».

### 3.3 Le résolveur — UNE passe, remplace les 4 chemins

```rust
// resolve.rs — la classe porteuse d'état (consigne « certains états dans le self »)
pub struct AttrResolver<'a> {
    registry: &'a AttrRegistry,
    errors:   &'a mut Vec<SemanticError>,
    ctx:      &'a mut LowerCtx,
}

impl AttrResolver<'_> {
    /// Point d'entrée unique : AST.annotations (sur n'importe quelle cible) → AttrSet validé.
    pub fn resolve(&mut self, anns: &[Annotation], target: AttrTarget) -> AttrSet {
        let mut set = AttrSet::default();
        for ann in anns {
            match self.registry.resolve_name(&ann.name) {
                Some(id) => self.resolve_known(id, ann, target, &mut set),
                None     => self.resolve_unknown(ann, target),   // forwards-compat (formalisée)
            }
        }
        set
    }
}
```

- `resolve_known` : construit l'`Attr` typé, appelle `handler.validate`, pousse dans le set,
  pousse les diagnostics. **Un seul** point de validation (ferme I-1…I-4 du rapport 01).
- `resolve_unknown` : conserve le comportement « non bloquant » actuel **mais le formalise** —
  émet un *warning* LSP (« annotation inconnue, ignorée ») au lieu de l'abandon muet, et garde
  l'`Attr` dans le set marqué `unknown` pour que les outils le voient.

---

## 4. `axle_codegen::attr_emit` (L3) — l'émission

Codegen ne change pas de philosophie : il **lit** l'`AttrSet` stampé. Les fichiers
`optimization/attrs/*` existants deviennent des lecteurs de `AttrSet` au lieu de lecteurs de champs.

```
  AVANT  optimization/attrs/inline_hint.rs : if matches!(f.inline_hint, Always) { add_fn_enum(ALWAYSINLINE) }
  APRÈS  attr_emit/fn_attrs.rs            : if f.attrs.has(attr_id::INLINE_ALWAYS) { add_fn_enum(ALWAYSINLINE) }
```

La SSOT des attributs LLVM n'est plus `ctx/attr/{api,names}.rs` : c'est
`axle_codegen_kernel::attributes`, derrière l'enum fermé `AttrKind`, « so the LLVM
spelling can never be a stray literal ». `ctx/attr/names.rs` ne garde que les noms à
valeur *string* (`FN_ALLOCKIND`, `ALLOC_FAMILY_*`) et `ctx/attr/api.rs` que
`memory_effect_spec`. La conclusion tient — `attr_emit` appelle l'API d'attache
existante au lieu de ré-épeler LLVM — seule l'adresse change.

La `reflect_table.rs` est traitée en détail au rapport 04 (clé `__type_id`, opt-in, watchdog).

---

## 5. Schéma avant / après — les 4 chemins deviennent 1 pipeline

```
  AVANT
    @derive ──► parser desugar ───────────────────────────────► ClassMembers synthétisés
    @link_name ─► sema string-match ──► HirFunction.link_name
    @vectorize ─► AST enum ─► HIR enum ─► codegen metadata  (×19 fichiers)
    @autre ────► (jeté)
    inline/cold/… ─► 53 passes ─► 47 champs HIR ─► 38 bits ─► readers codegen

  APRÈS
    @n'importe ─┐
                ▼
        AttrResolver.resolve(anns, target)        ◄── AttrRegistry (SSOT)
                ▼  (validate via handler)
        AttrSet stampé sur le nœud HIR
                ▼
        ┌───────────────┬─────────────────┬──────────────────────┐
        ▼               ▼                 ▼                      ▼
   handler.stamp   handler.reflect   codegen attr_emit     LSP (schema)
   (HIR transform) (table runtime)   (LLVM attrs / md)     (complétion/hover)
```

Un seul flux, un seul type qui circule, un seul point de validation, un seul endroit où déclarer
une annotation.

---

## 6. Réorganisation des dossiers (arborescence cible)

```
crates/
├── axle_attr/                          ← NOUVEAU crate L1 (donnée pure)
│   └── src/
│       ├── lib.rs                       re-exports + #![forbid(unsafe_code)]
│       ├── id.rs                        AttrId (newtype)
│       ├── target.rs                    AttrTarget + AttrTargetMask
│       ├── arg.rs                       AttrArg (valeurs typées)
│       ├── attr.rs                      Attr + AttrSet (+ helpers has/get/require/iter)
│       ├── schema.rs                    AttrSchema (nom, cibles, arité, reflectable)
│       └── error.rs                     AttrError (cible illégale, arg manquant, …)
│
├── axle_sema/src/attr/                  ← NOUVEAU sous-arbre L2 (politique)
│   ├── mod.rs                           façade : pub use registry, resolve
│   ├── registry.rs                      AttrRegistry + BUILTIN_ATTRS (la table)
│   ├── resolve.rs                       AttrResolver (porteur d'état, 1 passe)
│   ├── handler.rs                       trait AttrHandler + ValidateCtx/StampCtx
│   ├── attr_names.rs                    SSOT des noms ("inline", "link_name", …)
│   ├── attr_errors.rs                   SemanticError::attr_* (factories)
│   ├── handlers/                        UN FICHIER PAR ANNOTATION
│   │   ├── mod.rs                       re-exports des handlers
│   │   ├── inline.rs        cold.rs     fp_mode.rs    intrinsic.rs
│   │   ├── link_name.rs     derive.rs
│   │   └── loop/                        sous-dossier thématique (consigne)
│   │       ├── vectorize.rs   unroll.rs
│   └── reflect/                         requêtes compile-time
│       ├── mod.rs
│       ├── fields.rs                    fields_of(TypeId) → ordre déterministe
│       ├── methods.rs                   methods_of(TypeId)
│       └── query.rs                     attrs_of(item), has_attr(item, id)
│
└── axle_codegen/src/hir_codegen/attr_emit/   ← regroupe l'émission (remplace attrs/ dispersé)
    ├── mod.rs
    ├── fn_attrs.rs                      AttrSet(fn) → LLVM fn attrs (via AttrKind)
    ├── loop_attrs.rs                    AttrSet(loop) → !llvm.loop
    └── reflect_table.rs                 table runtime opt-in (rapport 04)
```

Principes appliqués (consigne) : **un fichier par thématique-action**, **sous-dossiers**
(`handlers/loop/`), **aucun fourre-tout** (les 8 handlers ne s'entassent pas à plat — les hints de
boucle ont leur dossier), **fichiers courts** (chaque handler vise < 120 lignes, le contrat ne
porte que 3 méthodes).

---

## 7. Conventions de nommage

| Élément | Règle | Exemple |
|---|---|---|
| Crate | `axle_<rôle>` | `axle_attr` |
| Module handler | `snake_case`, **nom de l'annotation** | `link_name.rs`, `vectorize.rs` |
| Type handler | `PascalCase` + suffixe `Handler` | `LinkNameHandler`, `InlineHandler` |
| Méthode de requête réflexion | verbe-first, sémantique | `fields_of`, `methods_of`, `attrs_of`, `has_attr` |
| Constante de nom | `SCREAMING_SNAKE_CASE` dans `attr_names.rs` | `LINK_NAME`, `VECTORIZE` |
| Factory d'erreur | `SemanticError::attr_<cas>` | `attr_illegal_target`, `attr_missing_arg`, `attr_bad_arg_type` |
| Helper d'accès | `is_/has_/get_/require_` | `AttrSet::has`, `AttrSet::require` |
| Booléen | préfixe `is_/has_/can_` | `schema.is_reflectable` |

> **Plus aucun littéral de nom d'annotation hors `attr_names.rs`.** Un watchdog
> (`check_no_inline_attr_name_literal.sh`, rapport 05) le garantit, sur le modèle des
> watchdogs ABI/labels existants.

---

## 8. Intégration LSP / vscode

Le `AttrRegistry` est la **source unique** que le LSP interroge — il n'a plus à connaître la liste
des annotations en dur (c'était l'un des risques actuels : la complétion LSP et le compilateur
divergent).

| Capacité LSP | Source | Effet |
|---|---|---|
| **Complétion** après `@` | `registry.iter_schemas()` | propose `inline`, `cold`, `link_name`, … avec leur signature d'args |
| **Hover** sur `@name` | `schema(id).doc` | affiche cibles légales + arité + reflectable |
| **Diagnostics** cible illégale / arg manquant | `AttrError` → `SemanticError::attr_*` | souligne `@vectorize` sur une `fn` avec quick-fix |
| **Semantic tokens** | `AttrTarget` connu | colore les `@…` reconnus distinctement des inconnus |
| **Goto / outline** | `AttrSet` sur le HIR | naviguer vers la déclaration d'une annotation (futur user-defined) |

Le LSP tourne sema en mode `for_lsp()` (rapport CLAUDE.md). Le résolveur d'annotations tourne **dans
les deux modes** (il est read-only côté forme) ; seul le `handler.stamp` (qui peut transformer le
HIR) est, comme aujourd'hui, gated hors LSP. Aucun changement de comportement hover/complétion sur
le code existant — uniquement des capacités *ajoutées*.

---

## 9. Frontières de couches & dépendances (R-01…R-09)

```
  L4  axle_cli · axle_lsp · axle_doc           (consomment le registry pour outillage)
       │
  L3  axle_codegen ── lit ──► AttrSet (depuis axle_attr)   ✓ jamais l'AST, jamais la forme HIR brute
       │
  L2  axle_sema ──── écrit ─► AttrSet ; possède le registry + handlers
       │
  L1  axle_attr ◄── axle_hir importe AttrSet pour le porter sur ses nœuds
       │            (axle_attr dépend de axle_common + axle_diagnostics uniquement)
```

Vérifications `@coherence` / `tools/watchdogs/check_layers.sh` :
- `axle_attr` ne dépend **jamais** de `axle_hir`/`axle_ast`/`axle_sema`/`axle_codegen` (pureté L1).
- `axle_codegen` ne dépend **jamais** de `axle_sema` (R-06) — il lit `axle_attr::AttrSet` posé sur le HIR.
- `axle_doc` peut lire le registry pour générer la page « annotations reference » automatiquement
  (supprime la dérive doc/code constatée au rapport 01).

---

## 10. Réponses point par point à « architecture de code souhaitée »

| Exigence consigne | Réalisation |
|---|---|
| Split thématique cohérent | `axle_attr` (donnée) / `attr/` (politique) / `attr_emit/` (émission) |
| Fichiers courts, split de charge | 1 handler = 1 fichier (< 120 L) ; le résolveur ne fait QUE résoudre |
| Bons noms fichiers/dossiers/fonctions | §7 ; `fields_of`, `LinkNameHandler`, `attr_names::LINK_NAME` |
| Simplifier le superflu (match inutiles, if-assign) | `resolve` remplace les 4 `match a.name` éparpillés par 1 dispatch table ; les `enum LinkName` ad hoc disparaissent |
| Dossiers thématique-action + enfants | `handlers/loop/{vectorize,unroll}.rs` |
| Pas de fourre-tout | handlers répartis, sous-dossier `loop/` |
| Constantes centralisées (errors.rs) | `attr_names.rs` (noms) + `attr_errors.rs` (messages) |
| Détecter doublons → helpers | `AttrSet::has/get/require` remplacent les accès par champ dupliqués (rapport 05) |
| Classes porteuses d'état + appels chaînés | `AttrResolver` (state: registry/errors/ctx) ; `AttrRegistry::builtin().register(..)` |
| Appels chaînés en doublon → helpers | `resolve(anns, target)` remplace la séquence validate+push+diag répétée |
| Respect des responsabilités | validation→handler.validate, décision→handler.stamp, émission→attr_emit |
| Prévenir/chasser les bugs | états illégaux I-1…I-5 fermés ; `Option` typé vs `false` ambigu |
| Optimiser le HIR avant LLVM plus facilement | une passe d'optim = un handler `stamp` enregistré, ordre via `requires` |

---

*Fin du document 02. Suite recommandée : `04-reflexion.md` puis `03-arbre-appel.md`.*
