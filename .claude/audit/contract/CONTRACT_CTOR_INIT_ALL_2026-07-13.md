# Contrat sema↔codegen — `ctor_inits_all`

**Date:** 2026-07-13
**Lens:** CONTRACT du fait `ctor_inits_all` (le constructeur initialise-t-il
**tous** les champs ?) et de son projeté per-type `requires_zero_init`. Impact :
la skip du `memset(self, 0)` pré-ctor. Angle correction/UB — on audite la
soundness de l'analyse (purement lexicale) et le **couplage aval au destructeur**
qui transforme une skip erronée en `__dtor(garbage)`. Distinct de la fiche
sprint-11 `CONTRACT_HIRFUNCTION_FIELDS` F3 (qui ne notait que la consommation
indirecte). CONSOLIDATION — aucune édition.

---

## Résumé

Le contrat est **sûr par construction dans la direction du memset** : toutes les
retombées défaut vont vers *émettre* le memset (clé absente ⇒ `true` ;
tout early-out sema ⇒ `ctor_inits_all = false`). Codegen ne lit **jamais** le
champ `ctor_inits_all` directement — seulement la map `requires_zero_init`
(`alloc/heap.rs:220`), projetée par la passe `zero_init` qui `requires ctor_init`
(ordre garanti au scheduler, `schedule.rs:76-81`). La chaîne à deux sauts est
correctement ordonnée et à sens unique.

Le vrai enjeu, et l'angle de cette fiche, est la **soundness de l'analyse
productrice** `body_writes_every_field` (`ctor_init.rs:69-110`) : elle est
**purement lexicale et top-level** (aucun dataflow, aucun merge de chemins). La
seule façon d'obtenir un UB est qu'elle compte un `self.field = …` qui **ne
s'exécute pas toujours** comme s'il initialisait le champ inconditionnellement.
Aujourd'hui le seul tel cas — une écriture lexicalement **après** un terminateur
top-level (`return`/`throw`) — est explicitement neutralisé par le garde
`break` (`ctor_init.rs:82-84`), régressions testées (`:224-239`). Ce garde est
**load-bearing** : sa suppression suppimerait un memset requis → champ non-init
→ et, pour un champ `HeapOwned<T>`, le destructeur synthétisé appellerait
`__dtor(pointeur_garbage)` (UB : free/deref errant), pire qu'une lecture de
garbage.

Aucun S1/S2 actif : le garde est en place et testé. Un S3 pour la fragilité de
l'analyse lexicale couplée au dtor ; des S4 documentaires.

---

## Matrice de couverture

| Élément | Producteur (sema) | Consommateur | Défaut sûr ? |
|---|---|---|---|
| `HirFunction::ctor_inits_all: bool` (`function.rs:440`) | `hir_analyses::ctor_init::run` (`ctor_init.rs:46-82`), calcul `:80` | **aucun lecteur codegen direct** ; lu par `zero_init` (sema) et `axle_mcp/src/introspect/facts.rs:39` (debug) | ✅ défaut `false` = memset émis |
| `HirProgram::requires_zero_init: HashMap<TypeId,bool>` (`program/mod.rs:592`) | `hir_analyses::zero_init::run` (`zero_init.rs:27`), `!ctor.ctor_inits_all` (`:81`) | `hir_codegen/read/class.rs:261` `requires_zero_init.get(&id).copied().unwrap_or(true)` | ✅ clé absente ⇒ `true` (memset) |
| skip du `memset(self,0)` | — | `alloc/heap.rs:194-195` `if read::class::needs_zero_init { emit_memset_zero }` | ✅ conservateur |
| dtor de champ `HeapOwned` non-set | `synth_dtor/field_cleanup.rs` émet `DropOwnedObject{nullable:true}` (`:176`) | runtime `__dtor` gardé null | ⚠️ **dépend** de `ctor_inits_all==false ⇒ memset` (voir F2) |

Ordre : `ctor_init` (`schedule.rs:174`) puis `zero_init`
(`schedule.rs:181-184`, `requires = &["ctor_init"]`). Dépendance déclarée au
scheduler, pas seulement par convention.

---

## Findings

> **Revérifié le 14 septembre 2026.** F5 est parti avec son sujet : la passe
> `field_reclaim` n'existe plus, repliée dans `drop_insertion::field_store`, qui
> n'évite plus le constructeur — `FieldStoreRule::Constructor` décline le
> **premier** store de chaque champ et tout store hors ligne droite, et relâche
> au second. Il ne consulte toujours pas `ctor_inits_all`, et il énonce la même
> raison que F5 donnait.
>
> À surveiller, postérieur à la fiche : `ClassFacts::zero_init` porte désormais
> le même fait que la table que codegen lit — deux porteurs pour une décision.


### F1 — Analyse purement lexicale / top-level : sûre en over-approx, mais aveugle (S3)
`body_writes_every_field` (`ctor_init.rs:94-132`) alloue `written[field_count]`,
parcourt les **positions top-level** — les statements *et* l'expression finale
`HirBlock::result` (`:125-131`), où le lowering gare le dernier `self.x = v` —
et ne coche un slot que pour un
`HirStmtKind::Expression → Assign → HirLValue::Field { origin==class, receiver==SelfExpr }`
(`mark_self_field_write`, `:175-196`). Un `if cond { self.x = 1 }`, une init via
helper, une boucle `for` — rien de cela ne coche : `ctor_inits_all` reste
`false` ⇒ memset émis. C'est **sûr** (opportunité manquée, jamais un UB) dans
cette direction. Les early-outs (`ctor_init.rs:56-72`) — non-constructeur,
layout absent, `field_count == 0`, `has_base` — retombent tous sur `false`, et
un ctor `may_throw` court-circuite l'analyse entière (`:80`) : la couverture de
champs ne prouve que le chemin normal, alors qu'un `self.field = <expr qui
throw>` déroule avant que le store atterrisse. La seule direction dangereuse
serait un construct que le walker prend pour un `self.field =` top-level
*inconditionnel* alors qu'il ne l'est pas — voir F2.

### F2 — Le garde `break` sur terminateur est load-bearing et couplé au dtor (S3, actif mais gardé)
`body_writes_every_field` casse la boucle sur
`HirStmtKind::Return(_) | HirStmtKind::Throw(_)` (`ctor_init.rs:106-109`), car une
écriture lexicalement après un terminateur top-level ne s'exécute jamais ; la
compter supprimerait le memset et laisserait fuiter un champ non-init. Un second
garde couvre le terminateur **niché** dans un `if` / une boucle / un `try` :
`contains_early_exit` (`:116-119`, sonde `HirVisit` `:143-147`) arrête le
décompte au même endroit, et coupe aussi l'expression finale (`tail_runs`). Ces
gardes sont **le seul point** où un bug de soundness produirait un UB. Et le coût
aval est amplifié : `synth_dtor/field_cleanup.rs:163-176` s'appuie sur le complément
du contrat — un champ `HeapOwned<T>` laissé non-set par un ctor non-total est
null-zéroté par le memset de `zero_init` (parce que `ctor_inits_all == false`),
et le dtor émet `DropOwnedObject { nullable: true }` (`:176`) pour garder
`__dtor(null)`. Si `ctor_inits_all` était **à tort** `true` pour un ctor laissant
un `HeapOwned` non-set, le memset serait skippé ⇒ le champ contiendrait du
garbage ⇒ `__dtor(garbage_ptr)` = **free/deref errant** (UB), strictement pire
qu'une lecture de garbage. Les gardes tiennent aujourd'hui (testés
`ctor_init.rs:352`, `:462`, `:483`, `:504`), mais la fiche les pointe comme le
couplage à surveiller à chaque évolution de `body_writes_every_field`.

### F3 — `has_base` ⇒ toujours `false` : conservateur, opportunité manquée (S4)
`field_count == 0 || has_base` retombe sur `ctor_inits_all = false`
(`ctor_init.rs:67-72`) : une classe avec base ne skippe **jamais** le memset,
car prouver la totalité exigerait de récurser dans le ctor de base (non modélisé).
Sûr. Coût : tout ctor d'une hiérarchie paie le memset même s'il initialise tout.
Documenté honnêtement en tête de fichier (`:11-20`).

### F4 — `calloc_elision` n'utilise pas `ctor_inits_all` (info, dé-confusion)
`hir_passes/array_idioms/calloc_elision.rs` est un peephole orthogonal
(dead-store de zero-fill de tableau, keyé sur `uninit_ok`/sémantique calloc),
**pas** un lecteur de `ctor_inits_all`. Les occurrences « memset »/« zero_init »
y sont de la prose. Aucun vecteur de risque partagé avec le contrat ctor — à ne
pas amalgamer lors d'un audit.


### F6 — Pas de re-dérivation codegen ; pas de panic (info, contrat OK)
Codegen ne lit que la map, et par la surface de lecture
(`hir_codegen/read/class.rs:261`), jamais le champ ; la décision `needs_zero_init`
vit en sema (`zero_init.rs`). SSOT préservée, CONV-001 respecté. Aucun
`unwrap`/`panic` en prod dans `ctor_init.rs`, `zero_init.rs`, ni sur le chemin
de lecture (le `get_mut` borné à `ctor_init.rs:193` couvre l'accès slot ; le
`.unwrap_or(true)` de `read/class.rs:261` est le défaut conservateur).

---

## Canaux de drift

| # | Canal | Mécanisme | Gravité | Atténuation |
|---|---|---|---|---|
| D1 | `ctor_inits_all` (per-fn) → `zero_init` → `requires_zero_init` (per-type) | dérivation à deux sauts inter-passes | (sûr) | ordre `requires=["ctor_init"]` (`schedule.rs:183`) ; clé absente ⇒ `true` |
| D2 | analyse lexicale ↔ exécution réelle du ctor | un `self.field=` compté doit être inconditionnel et dominer la sortie | S3 | gardes terminateur top-level (`ctor_init.rs:106-109`) **et** niché (`:116-119`), plus la porte `!may_throw` (`:80`), tous testés |
| D3 | skip du memset ↔ `__dtor` de champ `HeapOwned` | une skip erronée ⇒ `__dtor(garbage)` (UB), pas une simple lecture | S3 | `ctor_inits_all==false` ⇒ memset ⇒ champ null ⇒ dtor `nullable:true` (`field_cleanup.rs:176`) |

---

## Synthèse

- **S1/S2 :** aucun actif. La chaîne est à sens unique vers le memset ; tous les
  défauts émettent le memset ; codegen ne lit que la map, par `read/`, jamais le champ.
- **S3 :** **F1/F2/D2/D3** — l'analyse productrice reste syntaxique et son
  unique point de soundness (les gardes de terminateur) est couplé au destructeur :
  un bug y escaladerait une lecture de garbage en `__dtor(garbage)` (UB). Garde
  en place et régressé, mais c'est l'arête à surveiller à toute évolution.
- **S4 :** **F3** `has_base` ⇒ toujours `false` (opportunité manquée sûre) ;
  **F4/F5** dé-confusion (calloc_elision et field_reclaim ne lisent pas le champ).

**Verdict :** contrat **respecté**, fallbacks tous sûrs (direction memset),
CONV-001 OK (codegen lit la map, pas le champ ; logique de décision en sema).
La consolidation utile n'est pas une correction mais une garde de vigilance :
tout changement à `body_writes_every_field` doit préserver l'invariant « seuls
les `self.field=` top-level inconditionnels comptent », car son échec se paie en
UB côté destructeur, pas en simple garbage.

**Confiance :** haute — passe `ctor_init`, projection `zero_init`, ordre
scheduler, lecteur `read/class.rs`, et couplage `field_cleanup` tous tracés sur
le code.
