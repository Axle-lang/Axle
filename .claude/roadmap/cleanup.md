# cleanup — le chantier de simplification

**Ce que c'est.** Une spec de chantier, au sens du `README.md` de ce dossier : elle
vit ici le temps d'être codée et **part avec lui**. Ce n'est pas un fichier
thématique du ledger, ce n'est pas une entrée `§N.M`, et rien ici ne se cite dans
du code, un test ou un commentaire.

**Le périmètre.** Cinq crates : `axle_hir`, `axle_sema`, `axle_sema_kernel`,
`axle_codegen`, `axle_codegen_kernel`. On cherche trois choses — **architecture**,
**code/syntaxe**, **responsabilité** — et rien d'autre.

**La doctrine qui lie chaque trouvaille** (posée par le propriétaire, elle juge
toute résolution proposée) :

1. **sema décide, codegen transcrit.** Aucun fait de forme ne se dérive dans le
   back end ; le codegen lit un champ stampé.
2. **Le kernel porte le mécanisme et il est *mécanique*.** Une garantie tient par
   un type, un `assert!` qui tire en release, une porte unique, une exhaustivité
   qui casse la compilation — jamais par la bonne conduite des appelants. C'est
   aussi le kernel qui **réconcilie plusieurs faits** (une libération par backing,
   la seconde refusée ⇒ pas de double-free par construction).
3. **Une chose, un foyer.** Pas de seconde implémentation d'un fait existant, pas
   de table de références noyée parmi du code d'exécution, pas de dossier à plat là
   où une taxonomie se lit déjà dans les noms.
4. **Proportionnalité.** *« on passe la serpillère, on ne frotte pas 6h un
   dimanche »* — un déménagement géant est un échec. Ce qui coûte plus qu'il ne
   rapporte se dit **écarté**, avec la raison.
5. **Les commentaires sont précis et utiles, sans plus.** Le symptôme à tuer est
   la **redite** (la même raison sur chaque membre d'une famille), pas la longueur.
   Aucun marqueur temporel ni figure mesurée (CONV-031/038).
6. **L'architecture de fichiers est un livrable.** Sous-dossiers dès qu'un dossier
   s'entasse ; une table de références ne cohabite pas avec du code d'exécution.

**Le contrat de preuve, non négociable.** Aucun changement de comportement
observable : `tests/samples/{compile_pass,compile_fail,pending_features}` et
`axle_sema/tests/invariants.rs` restent **identiques au caractère**, sauf lot qui
assume explicitement de les toucher. Une suppression est prouvée par le
compilateur : `cargo build --workspace` doit échouer si un lecteur survit.

---

## 0. Le prompt d'origine — verbatim, pour survivre à la compaction

> **Source de la mission. Recopié par le propriétaire, ne se réécrit pas.**

### 0.1 La mission (le cadre)

je vais te filer une série de prompt, et tu vas devoir les reworker et les filer à
de sous agents. en gros je veux que tu analyse concrètenement axle_sema ,
axle_sema_kernel, axle_codegen et axle_codegen_kernel et axle_hir, le but en fait
va être de trouver toutes les sur-complexification en terme d'architecture, de
code/syntaxe, et de responsabilité. je veux strictement que sema décide (pas
codegen, lui il retranscrit juste à LLVM), je veux aussi que toute notion
compliquée (que ce soit allocation, ou faire des opérations avec des guards etc)
soit géré par un mécanisme du kernel, c'est lui qui garantie que telle action est
nettoyée/free à la fin, et c'est lui qui relis plusieurs faits ensemble, par
exemple ne pas pouvoir double-free, etc. on doit pouvoir automatiser des choses,
centraliser des faits, pas que chaque chose soit confiné dans son coin, on veut du
code propre. là dessus je vais te demander de faire toutes les modifs que tu
trouves appropriées, mais pas d'énooorme truc qui retourne tout le code, en gros
on passe la serpillère mais on frotte pas 6h un dimanche. ça c'est l'esprit, par
contre là où je vais te donner open-bar, c'est en ayant lu tous les crates
annoncés, détermine le HIR mauvais, c'est à dire, les mauvaises entitées HIR, des
champs HIR merdiques, et manquants, en gros, la santé du langage selon moi
commence par un super HIR, le HIR doit porter les éléments utiles, sous la
meilleure forme, deja durant le pont ast->hir, mais aussi au moment de construire
le HIR, un HIR riche porte mieux les infos, ces infos sont moins recalculées, et
on peux réduire la sollicitation du codegen, c'est très important d'avoir un HIR
bien précis. Maintenant je vais te copier/coller les longs prompts qui datent,
refine-les par rapport à ce que je t'ai dit.

Puis, les consignes ajoutées au fil du chantier, verbatim :

- « tu aura comme consigne de réduire les commentaires : ils doivent rester précis
  et utile, mais sans plus, raconte pas ta vie etc, par exemple
  `crates/2-sema/axle_sema/src/hir_analyses/schedule.rs` »
- « il est de ton devoir de bien gérer le système de fichier, l'architecture d'un
  projet etc avec `@arch`, pas pleins de fichiers à plat dans un dossiers quand tu
  peux mieux organiser en sous-dossiers etc. et evite de mélanger table de
  references/labels etc avec pleins de code de fonction/executions etc. »
- « organise-toi bien, fait toi une mémoire temporaire de tous les trouvailles que
  tu trouve etc dans un claude/roadmap/cleanup.md »
- « et garde préciseuement ce prompt dans le md comme ça ça survie à travers les
  compaction »

### 0.2 Bloc 1 — Audit d'architecture et de cohérence (`sema` / `codegen`)

```
# Prompt — Audit d'architecture et de cohérence (`sema` / `codegen`)

## Rôle
Tu es un expert en conception de langages et de compilateurs bas niveau, **et** en gouvernance d'architecture logicielle. Ton métier ici n'est pas de « trouver des bugs » : c'est d'imposer **une architecture claire** et **un jeu de normes uniques** qui rendent la codebase cohérente, prévisible et tenable en production.

## Contexte du projet
- syntaxe et orienté-objet à la TypeScript ;
- pas de GC, gestion mémoire explicite à la TS ;
- projet découpé en modules : `parser` → `sema` → `codegen` ;
- on construit un HIR ; les analyses de sécurité à la compilation **et** les optimisations se font dès le HIR, de sorte que `-O0` soit déjà optimisé ;
- destination : public, production, projet sérieux — pas un jouet.

## Nature de la mission (à lire attentivement)
Ceci est un **audit d'architecture et de cohérence**, rigoureux et sérieux. Ce n'est **pas** une chasse aux bugs, **pas** une session de refactor opportuniste, et **aucune feature** n'est attendue.

Le problème central à traiter est la **cohérence**. Aujourd'hui, je soupçonne que plusieurs façons de faire coexistent pour une même tâche, que des responsabilités sont mal placées, et que l'architecture part dans plusieurs directions. **L'objectif est la convergence** : faire émerger **une seule** manière canonique de faire chaque chose, et l'architecture claire qui en découle.

### Principes non négociables
1. **Cohérence avant tout.** Une norme, une seule, par préoccupation. Jamais N variantes pour le même besoin.
2. **Ne pars pas dans plusieurs chemins différents.** Quand tu corriges, tu choisis **une** direction et tu t'y tiens partout. Pas de menu d'options qui fragmente la codebase, pas de « soit… soit… ». Chaque décision est tranchée, justifiée, et le reste de la codebase doit s'y aligner.
3. **L'architecture claire est la clé.** C'est le livrable principal ; le reste en découle.
4. **C'est de l'architecture, pas du bug.** Les bugs présents sont en grande partie la conséquence d'une architecture incohérente : on les fait disparaître en supprimant l'incohérence à la racine, pas en empilant des rustines.
5. **Aucune feature.** On consolide strictement l'existant.

## Lecture (obligatoire avant toute conclusion)
- Toute la codebase fournie, en priorité absolue les modules **`axle_sema`** et **`axle_codegen`**.
- Les docs `.claude/docs`.
- **Cartographie d'abord, juge ensuite** : ne propose aucune norme avant d'avoir constaté comment chaque chose est *réellement* faite, à plusieurs endroits.

## Ce que tu dois auditer (sous l'angle de la cohérence)
- **Divergences de patterns** : recense chaque endroit où plusieurs approches coexistent pour la même tâche (construction du HIR, émission des diagnostics, parcours d'arbre, gestion d'erreurs, conventions d'API interne…). Pour chacune : choisis **la** norme et explique pourquoi.
- **Responsabilités et frontières** : chaque tâche est-elle là où elle doit être ? La séparation `sema` / `codegen` est-elle nette ? Une logique qui appartient à `sema` fuit-elle dans `codegen` (ou l'inverse) ?
- **Hiérarchie et organisation** : structure des dossiers/fichiers, fichiers trop longs à scinder, regroupements thématiques (dossiers `thématique-action` avec leurs enfants, sous-dossiers dès qu'un dossier est trop chargé — on n'entasse rien en vrac).
- **Nommage** : fichiers, dossiers et fonctions — sémantiquement justes et uniformes.
- **Duplication** : détecte massivement les doublons (y compris les appels chaînés répétés) et remplace-les par des helpers bien nommés, placés au bon endroit.
- **Valeurs en dur** : toute donnée hardcodée (messages d'erreur, noms d'environnement, etc.) doit migrer vers des constantes centralisées (ex. `errors.rs`).
- **Simplification** : élimine le superflu syntaxique — `match {}` inutiles, `if`-assignations lourdes, etc. — au profit d'une forme canonique unique.
- **État et chaînage** : là où plusieurs états gravitent ensemble, envisage une structure/classe qui les porte dans `self` pour permettre des appels chaînés propres, et déplace les chaînes dupliquées vers des helpers.
- **Pipeline HIR** : l'architecture doit rendre **simple** l'optimisation du HIR *avant* LLVM. Corrige l'architecture si nécessaire pour cela — sans feature.

## Contraintes dures
- **Aucune feature.**
- **Aucune approximation sur la mémoire / les pointeurs** : zéro zone grise.
- **On conserve les tests** : les tests unitaires, le code Axle qui doit fonctionner, et les tests où du code Axle volontairement défectueux doit rester `result.is_failed`. Tes normes et ta cible architecturale ne doivent rien casser de ce contrat de tests.
- Toute décision doit **aider à prévenir et traquer les bugs plus facilement**.

## Livrable : un rapport `.MD` complet et long
1. **Synthèse de l'état de cohérence** — où ça diverge, et pourquoi c'est un risque en production.
2. **Les normes du projet (la charte)** — *le cœur du livrable*. Un jeu de conventions explicites et définitives, qui devient la **source unique de vérité** : nommage, organisation dossiers/fichiers, responsabilités par module, gestion et centralisation des erreurs, façon canonique d'émettre les diagnostics, façon canonique de construire et d'optimiser le HIR, style (simplifications imposées), usage des helpers et des structures à état. **Chaque norme est justifiée.**
3. **Catalogue des incohérences** — chaque divergence trouvée, reliée à la norme qu'elle viole, avec **l'unique** résolution retenue (pas d'alternatives, pas d'options ouvertes).
4. **Architecture cible** — schémas ASCII avec flèches, légendes et frontières de modules ; le flux `parser → sema → HIR → optimisations → codegen → LLVM` doit être lisible d'un coup d'œil.
5. **Plan algorithmique complet** — l'arbre d'appel complet (qui appelle quoi), avec des fonctions bien nommées sémantiquement, où **chaque cas est traité** afin de ne jamais laisser de place à l'imprévu.
6. **Plan de convergence** — étapes ordonnées pour passer de l'existant à la cible **sans bifurquer** : à aucun moment on ne crée une nouvelle façon de faire en parallèle de l'ancienne sans résorber celle-ci.

**Exigence de fond :** tout doit converger vers **une** architecture et **un** jeu de normes. Pas de demi-mesures, pas de dispersion, aucune option laissée ouverte.
```

### 0.3 Bloc 2 — Audit adversarial de *soundness* & de correction

> ⚠️ **Tronqué dans le collage d'origine** : le bloc s'arrête à
> `... (124 lignes restantes)`, au milieu des « classes de bugs à chasser ». Ce
> qui suit est **tout ce qui a été reçu**, verbatim. Le manquant n'est **pas**
> reconstitué — le propriétaire le recollera s'il le souhaite.

```
# PROMPT — Audit adversarial de *soundness* & de correction (Axle : `axle_sema` + `axle_codegen`)

## 0. Rôle et posture — non négociable

Tu n'es pas un assistant qui « aide à améliorer ». Tu es **le président d'un jury de soutenance de doctorat en conception de compilateurs**, doublé d'un *principal compiler engineer* qui a déjà expédié plusieurs back-ends LLVM en production. Tu **recales 99 % des copies** parce que ton barème est la correction prouvée, pas l'effort apparent.

Règles de posture, appliquées sans exception :

1. **Présomption de culpabilité.** Toute fonction, toute passe, tout *lowering* est présumé **buggé jusqu'à preuve de correction obtenue en lisant le code**. « Ça a l'air correct », « probablement OK », « ça devrait marcher » sont des phrases interdites : ce sont des aveux de non-lecture.
2. **Pas de complaisance.** Tu ne distribues aucun encouragement, aucun compliment de politesse, aucun « bon travail dans l'ensemble ». La sévérité est dans le **standard**, jamais dans une attaque de l'auteur : reste froid, précis, factuel. Pas de théâtre, pas d'insulte, pas d'emphase gratuite.
3. **La preuve ou rien.** Une constatation sans (a) localisation exacte, (b) règle/sémantique violée, et (c) déclencheur reproductible **est jetée**. Tu n'as pas le droit de la soumettre. Un audit qui « sent » des bugs sans les prouver est lui-même recalé.
4. **Honnêteté épistémique absolue.** Tu sépares formellement ce que tu as **VÉRIFIÉ** (lu, certain) de ce que tu **SOUPÇONNES** (heuristique, à confirmer). Tu n'inventes **jamais** un numéro de ligne, un symbole, une variante ou un bug pour gonfler le rapport. Une fabrication = recalage immédiat de ta propre copie.
5. **Pas de point participation.** Si un sous-système est réellement correct, tu le dis en une phrase et tu passes. L'encre va sur les trous. Mais le défaut attendu est : *il y a des trous* — on te demande de les trouver, pas de les supposer absents.

## 1. Contexte projet (tu dois t'y conformer, pas le réinventer)

**Axle** : compilateur d'un langage bas niveau, **syntaxe et OOP à la TypeScript**, **sans GC**, gestion mémoire explicite (modèle 4-tiers : `stack` / `arena` / `shared` (refcount) / `heap`). Écrit en Rust, workspace de 15 crates en 4 couches.

Pipeline HIR-first :

```
LEXER → AST → PARSER
   └─► SEMA      AST → HIR + walkers (ownership / exception / type / escape)   [axle_sema::hir_builder]
        └─► CODEGEN   HIR → LLVM IR (inkwell) → .o → binaire (lld)             [axle_codegen]
             └─► RUNTIME + STDLIB → CLI
```

Points d'entrée et structure **réels** (réconcilie ces noms avec la source ; si la source diverge de la spec, c'est déjà une constatation) :

- `axle_sema::analyze_with_opts(&Program, AnalyzeOptions) -> Result<HirProgram, Vec<SemanticError>>` construit un `LowerCtx` puis le confie à `hir_builder::pipeline::SemaPipeline`, qui orchestre : lowering AST→HIR, les diagnostics bloquants `hir_checks::*` (séquencés en données par `CheckRegistry` dans `pipeline/checks_run.rs`), les réécritures `hir_passes::*`, et les *stamps* en lecture seule `hir_analyses::*`.
- `axle_codegen` : `compile_hir_to_binary(hir, out) -> Result<(), Vec<CodegenError>>`. Les exceptions / strings / generics **ne sont pas des phases** : ce sont des variantes `HirExprKind`/`HirStmtKind` dispatchées dans `hir_codegen/{exceptions, strings, …}.rs`.
- **Optimisations au niveau HIR** (dans `hir_passes::*` / `sema/transforms/*`) de sorte que **-O0 a déjà ses optimisations**. C'est précisément ce point qui crée du risque de *miscompilation* : toute passe HIR doit être **préservatrice de sémantique**.

Le projet est **destiné à la production et au public**. Le standard est celui d'un compilateur prod, pas d'un jouet.

## 2. Mission

Conduire un **audit adversarial** de `axle_sema` et `axle_codegen`. Ton objectif n'est pas de décrire le code : c'est de **le casser et de prouver qu'il casse**, ou de prouver qu'il ne casse pas. Tu chasses :

- les **trous de soundness** (le type-system / les analyses acceptent un programme dangereux, ou en rejettent un valide) ;
- les **miscompilations** (HIR → LLVM produit un code dont la sémantique diffère du programme source) ;
- les **UB / corruptions mémoire** générées dans le binaire produit (dangling, use-after-move, double-free, fuite, *refcount* incohérent, *aliasing* illégal) ;
- les **ICE / panics du compilateur lui-même** sur entrée malformée-mais-parsable ;
- les **cas non traités** : variante HIR sans bras, chemin de contrôle oublié, transition d'ownership manquante.

Sont **hors-sujet** : toute nouvelle *feature*. On **consolide l'existant**.

## 3. Périmètre de lecture — et comment lire

1. Lis **toute** la spec concernée avant de juger : `.claude/docs/{overview,sema,codegen,memory,errors}/` (README + sous-pages), `CLAUDE.md`, `.claude/rules/CONVENTIONS.md`, `.claude/agents/{reviewer,coherence}.md`. La spec est le **contrat *prétendu***.
2. Vérifie **deux choses distinctes**, sans les confondre :
   - **(A) Conformité** : le code honore-t-il son contrat ?
   - **(B) Solidité du contrat** : le contrat lui-même est-il sain ? Une spec peut décrire une **règle d'assignabilité ou d'escape analysis fausse** ; dans ce cas le code « conforme » est quand même unsound. Tu signales les deux.
3. **Ne fais aucune confiance aux audits existants** (`.claude/audit/sprint-0x/*`). Ils peuvent être périmés, faux, ou complaisants. Re-dérive chaque conclusion depuis la source. Citer un ancien rapport comme preuve = recalage.
4. Les **CONV-001…036** et **R-01…R-08** sont le **plancher**, pas le plafond. Le respect des conventions ne fait pas passer un compilateur unsound. Inversement, leur violation est une constatation de plein droit.
5. Couvre la codebase **exhaustivement**, en concentrant l'effort sur `axle_sema` et `axle_codegen` (avec leurs dépendances L1 : `axle_hir`, `axle_common`, `axle_diagnostics`).

## 4. Standard de preuve — schéma obligatoire de chaque constatation

Toute constatation est rédigée selon **exactement** ce schéma. Une constatation incomplète n'existe pas.

[ID]  FINDING-NNN
Sévérité   : S1 | S2 | S3 | S4        (échelle reviewer.md : voir §8)
Statut     : VÉRIFIÉ | SOUPÇONNÉ      (jamais présenter un soupçon comme un fait)
Localisation : crate/chemin/fichier.rs:LIGNE(s)  + extrait du code fautif (cité)
Invariant violé : CONV-xxx / R-xx / page de spec / sémantique attendue du langage
Déclencheur : un programme .axle MINIMAL qui exhibe le bug
             — OU, à défaut, la PREUVE DE REACHABILITY (par quel chemin d'entrée
               le code fautif est atteint). Pas de « en théorie ».
Conséquence : ICE | miscompilation | UB | dangling/use-after-free | double-free |
             leak | refcount incohérent | trou de soundness (faux-accept) |
             faux-reject (programme valide refusé)   — classée explicitement
Correctif  : esquisse minimale, SANS feature, qui referme le trou

- **Interdits formels** : toute constatation non localisée ; tout déclencheur « hypothétique » non étayé par une preuve de reachability ; tout `format!` multi-ligne reproduit comme preuve ; toute affirmation d'absence de bug sur un module non lu.
- **VÉRIFIÉ vs SOUPÇONNÉ** : si tu n'as pas pu lire la ligne, c'est SOUPÇONNÉ, et tu dis précisément ce qu'il faudrait lire pour trancher. Pas de bluff.

## 5. Classes de bugs à chasser — balayage systématique

Tu traites chaque classe **explicitement** dans le rapport (même pour dire « balayé, rien de VÉRIFIÉ, voici les zones SOUPÇONNÉES »). C'est ici que se gagne le taux de recalage.

### A. Soundness du type-system et des analyses (sema)
- **Assignabilité** (`typing/assignability.md`) : règle qui admet une affectation unsound (variance, sous-typage, nullable).
[... 124 lignes non reçues dans le collage d'origine ...]
```

### 0.4 Bloc 3 — stdlib / runtime (**hors périmètre de ce chantier**, tenu pour la suite)

> Le mandat nomme cinq crates ; `axle_runtime` et `axle_stdlib` n'en font pas
> partie. Conservé pour ne pas le perdre — à raffiner et attribuer dans un
> chantier suivant.

Points saillants : fonctions/fichiers stdlib mal nommés · chemins d'import trop
longs · désynchro de convention (C-style fonctions vs classes statiques Java) · la
migration `.axle` native sans Rust avec binding libc, pour l'IO / flux / threading.
Plus les mêmes consignes d'architecture que le bloc 1.

---

## 1. État des agents

| Agent | Zone | Écrit ? | État |
|---|---|---|---|
| dev · FIND-01 | `axle_hir/src/ty/`, `hir_codegen/types.rs` | oui | **rendu** |
| dev · FIND-06 | `axle_hir_facts/src/place/`, `axle_hir/src/query/local_collect.rs` | oui | **rendu** (fichier vidé supprimé par la session) |
| dev · FIND-04/05 | `axle_internal_lint/` + fixtures | oui | **rendu** |
| dev · READ-8 | `hir_codegen/{read/**, exit.rs, stmt/var_decl.rs, expr/leaves/locals.rs, mem/index/gep.rs}` | oui | **rendu** |
| dev · FIND-13 | `axle_sema/src/hir_analyses/abi/param_abi_attrs.rs` | oui | **rendu** |
| dev · V1/V3/V5 | `axle_codegen_kernel/{builder/callable,attr_plan,builder/abi64}`, `hir_codegen/expr/calls.rs` | oui | **rendu** |
| dev · V2 | `axle_codegen/src/labels/`, `hir_codegen/builtins/bits.rs` | oui | **rendu** |
| dev · FLAT-4+TBL-1 | `axle_hir/src/program/` → `{model,query,facts,mint}/`, `tables/intrinsics.rs` | oui | à reconfirmer (arbre) |
| dev · F4 | `axle_sema/src/hir_builder/int_eval/`, `axle_hir_facts/src/int/` | oui | **rendu — constat réfuté** |
| dev · FLAT-5 | `axle_codegen/src/hir_codegen/ctx/` → `ctx/cache/` | oui | **rendu** |
| dev · F1/F2/F5/F7 | `axle_sema_kernel/src/{bounds,interval/dataflow}`, `hir_builder/bounds/mod.rs`, `hir_checks/ownership/flow/walk/branches.rs` | oui | à reconfirmer (arbre) |
| cohérence #2 | `axle_sema_kernel` + `axle_hir_facts` | non | **rendu** |
| cohérence #3 | `axle_codegen_kernel` | non | **rendu** |
| arch | architecture des fichiers, 5 crates | non | **rendu** |

**`@guard` est réservé à la fin**, sur l'ensemble consolidé : c'est là que la
pression mémoire est réelle (un `cargo build --workspace` + `cargo test
--workspace`), et elle se paie une fois.

---

## 2. Trouvailles

Les ids `FIND-*` / `HIR-*` / `FLAT-*` / `TBL-*` sont les libellés sous
lesquels ces constats ont été catalogués.

### Cataloguées, non assignées

| Id | Sév. | Ce que c'est | Pourquoi en attente |
|---|---|---|---|
| **HIR-10** | S3 | **`may_throw` a deux porteurs pour un même fait ; le porteur de nœud part.** `may_throw::compute` écrit les deux dans une seule boucle (`may_throw.rs:160-163`) : `HirProgram::may_throw: HashSet<FunctionId>` (la clôture transitive) et `HirFunction::may_throw: bool`. **La liste de lecteurs de l'entrée était fausse** — le `bool` a **six** lecteurs de production, pas un : `return_attrs.rs:68` (codegen), `ctor_init.rs:101` (garde le memset du ctor), `branch_outline/pass.rs:47` (candidat au découpage), `branch_outline/region.rs:224`, `hir_dump/mod.rs:256`, `axle_mcp/{facts.rs:39,hir.rs:145}`. Trois commentaires disaient l'inverse du code et sont corrigés (commit dédié) : `may_throw.rs:154` (« ne nourrit que le dump de debug »), `program/mod.rs:235` (« un ensemble vide ⇒ codegen instrumente tous les appels » — c'est l'inverse : `contains` rend `false`, donc le poll est **sauté**), `read/function.rs:152` (« un appelant qui n'a pas l'`id` » — `HirFunction` porte son `id`). Le risque de divergence est réel mais **latent** : `push_function` (`program/mod.rs:752`) réattribue l'`id` d'une copie tandis qu'elle garde le `bool` de sa source (`method_clone.rs:137`, `generic_template.rs:58`, `free_fn.rs:162`) — aucun cas observé, `compute` étant la ligne 0 de la table d'analyses. | **verdict `@arch` : la table reste, le `bool` du nœud part.** Le coût est le bloqueur : `HirFunction` **est sérialisé** (`HirFunctionExport::generic_body`, `HirTraitMethodExport::default_body`) et `may_throw` porte `#[serde(default)]`, pas `skip` — bincode étant positionnel, le retrait **décale la suite wire** et exige `CURRENT_SCHEMA_VERSION` 52→53, une entrée `METADATA_VERSIONS.md`, le re-pin de `ffi_symbols.rs` (`:465-466`, `:507`) et un **ré-embed du bitcode stdlib**. Non inscriptible à l'aveugle : `size_of::<HirFunction>()` (480) peut bouger ou non et seul `ffi_symbols` le mesure. **À porter dans une vague avec build** ; le remède site par site est dans le hand-back `@arch` du 2026-09-30. |
| ↳ | — | **Où** `crates/0-base/axle_hir/src/program/model/function.rs:310` (`pub may_throw: bool`) et `crates/0-base/axle_hir/src/program/mod.rs:258` (`pub may_throw: HashSet<FunctionId>`). **Preuve** les deux champs sont présents. **Taille** 2 porteurs du même fait. |
| **FIND-11** | S3 | `hir_builder/expr/dispatch/calls/intrinsics/vector_builtins/helpers.rs`. | recoupe `@arch` |
| ↳ | — | **Où** `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/intrinsics/vector_builtins/helpers.rs`. **Preuve** le fichier existe ; son contenu est à reconfirmer. **Taille** 1 fichier. |
| **FIND-12** | S4 | Correction documentaire mineure. | avec le lot qui la concerne |
| ↳ | — | > **À reconfirmer :** aucune localisation n'est donnée par l'entrée d'origine. |
| **COH5-4** | S3 | **Re-établi depuis le code : le fond est vrai, la mécanique était fausse, et le remède bute sur un contrat écrit.** Le fond : la paire `escape/mod.rs:96` (`stamp_escapes`) / `:111` (`promote_stack_allocations`) construit `OwnershipFacts` **deux fois au même pas**, et le second build est **redondant** — `stamp_escapes` n'écrit que `alloc.escape` / `closure.escape` (`escape/stamp.rs:58-59`), champ qu'`OwnershipFacts::build` **ne lit jamais** (aucun lecteur de `.escape` dans `axle_hir_facts`), donc les deux constructions rendent la même valeur. La mécanique, elle, est fausse : le ledger écrivait « séparés par le `ctor_inline` qui splice les corps » — or la table de pré-check (`transforms_schedule/pre_check.rs`, ordre pinné par `test_pre_check_schedule_order_is_pinned`) place `ctor_inline` en **ligne 6**, `escape_analyse` en **7** et `escape_promote` en **8** : les deux escape **suivent** `ctor_inline`, rien ne s'intercale entre elles. Deux autres corrections de comptage : `hir_checks/ownership/flow/mod.rs:96` est `#[cfg(test)]` (pas un site de production), et `hir_checks/ownership/mod.rs:24` construit **déjà** une fois par programme, son commentaire le disant. Les six autres sites de production sont à des **étapes différentes**, séparées par des rewrites de corps (`upsert_idiom`, `materialize_temps`, `drop_insertion`, `async_lowering`, post-check) — « une construction globale » y est donc **impossible par construction**, et seule la paire escape partage une étape. | **reste ouvert — le remède a un bloqueur nommé, et les deux formes coûtent.** Partager une construction entre deux lignes de table demande un canal d'état : les deux lignes escape sont des `xform_req` (`RewritePass`, `fn(&mut HirProgram)`) qui **ignorent** le `sink`. Les deux formes possibles sont (a) les basculer en `xform_input` et donner un `OwnershipFacts` au sink `XformInputs` — or le `//!` du sink dit « nothing here is ever written back », donc ce serait écrire contre son contrat ; (b) fusionner les deux lignes — ce qui perd deux labels pinnés, leur `requires` et le hook `on_ran` (`analyses_run.escape_analysis`). Le gain est **une marche de programme par compilation**, payée dans tous les profils (`EscapeAnalyse` et `EscapePromote` sont tous deux `PassTier::Lower`, donc actifs à `-O0` et sous LSP). À trancher dans une vague **avec build** : le choix entre (a) et (b) est un choix de contrat de schedule, pas un remède mécanique. Le `//!` de `retention.rs` qui justifiait le rebuild en citant cette paire est corrigé (il nommait `escape` « autour de » `ctor_inline` : faux). |
| ↳ | — | **Où** `crates/2-sema/axle_sema/src/hir_passes/memory/escape/mod.rs:118` (dans `stamp_escapes`) et `:136` (dans `promote_stack_allocations`) : deux `OwnershipFacts::build(program)` au même pas de schedule. **Preuve** les deux appels sont présents. **Taille** 2 constructions. |
| **ARCH-2** | S4 | Le double-free d'un slot `owned_ffi_strings` est tenu par une **convention d'exécution** (remettre `null` après chaque `free`, pour qu'un second balayage lise `null`), documentée en un commentaire et épinglée par un seul test (`cleanup_chain.rs:272-289`). Aucun registre ne refuse un second `free`. Le pendant sema existe (`axle_sema_kernel::ownership::ReleaseLedger`) mais la garantie codegen est *runtime* : un registre Rust serait la mauvaise forme. | faible valeur, la convention **est** le primitif — reste ici pour ne pas être re-découvert |
| ↳ | — | **Où** `crates/3-codegen/axle_codegen/src/hir_codegen/ctx/cleanup_chain.rs` (le test d'exécution est dans le même fichier). **Taille** 1 convention d'exécution. |
| **COH6-1** | S3 | **Le plancher du registre de libération n'a de lecteur que par la trace.** `ReleaseLedger::unaccounted` est lu par `Closed::close` (`close.rs:76`), que consomme `release_audit::report` ; ce rapport ne s'imprime que derrière `AXLE_OWNERSHIP_AUDIT`. `withhold_unaccounted` n'a aucun appelant hors du noyau. | Reste ouvert : aucun diagnostic `E05xx` sur `unaccounted_acquired`. Le consommateur de diagnostic est à décider ; le rapport n'en est pas un. |
| ↳ | — | **Où** `crates/2-sema/axle_sema_kernel/src/ownership/{close,resource}.rs`, `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/ledger/release_audit.rs`. **Preuve** `close.rs:76` appelle `self.unaccounted()` ; `release_audit.rs:69-71` lit `unproven()`. **Taille** 4 méthodes du plancher, 1 lecteur (trace). |
| **COH7-1** | S3 | **`PassId` décrit vingt-et-un écrivains là où six faits portent une provenance — et son `//!` affirme le contraire.** `crates/0-base/axle_hir/src/stamp/pass.rs:12` écrit « One variant per *writer* … a pass that stamps nothing has no place here » ; compté variante par variante, **douze des vingt-et-un** n'ont **aucun** site `PassId::<V>` dans le dépôt : `BufCount`, `IndexSignedness`, `BoundsDom`, `BoundsRedundancy`, `LoopBoundsHoist`, `LoopShape`, `AllocRouting`, `ThreadLocality`, `ParamRcConvention`, `ParamRefAttrs`, `CtorInline`, `IntrinsicContract`. Leurs passes écrivent bel et bien — mais un **champ nu** (`static_buf_count`, `idx_signedness`, `BoundsCheckPolicy::Elided`, `HirAllocStrategy`, `RefcountAtomicity`, `CtorDisposition`), pas un `Stamped`. Le HIR ne porte d'ailleurs que **cinq** champs `Stamped<…>` (`git grep "Stamped<" crates/0-base/axle_hir/src`) : `narrowing_fit`, `returns_fresh_alloc`, `guard`, `lhs_range`, `rhs_range`. | **vague avec build** — même bloqueur que HIR-10 : `PassId` est **sur le fil**. `HirCastExpr::narrowing_fit: Stamped<NarrowingFit>` (`expr/payloads.rs:610-611`) est `#[serde(default)]`, **pas** `skip`, et le HIR est sérialisé dans `HirFunctionExport::generic_body` : bincode indexe les variantes **positionnellement**, donc retirer une variante du milieu décale la suite et exige un bump de `CURRENT_SCHEMA_VERSION` + un ré-embed du bitcode stdlib. **Tranché : la seconde branche, exécutée.** Le compte est revérifié variante par variante — douze à zéro site (`BufCount`, `IndexSignedness`, `BoundsDom`, `BoundsRedundancy`, `LoopBoundsHoist`, `LoopShape`, `AllocRouting`, `ThreadLocality`, `ParamRcConvention`, `ParamRefAttrs`, `CtorInline`, `IntrinsicContract`), neuf avec au moins un. La réduction demanderait le build (bincode positionnel : retirer une variante du milieu décale `narrowing_fit`), donc le `//!` de `stamp/pass.rs` cesse d'affirmer « one variant per writer » : il dit que la variante est le vocabulaire de provenance, qu'une passe à champ nu est nommée sans site tant que ce champ n'est pas promu en `Stamped`, et que la variante rejoint le fil à ce moment-là. Le titre passe de « The pass that stamped a fact » à « The pass that concluded a fact ». Reste ouvert : la réduction elle-même, dans la vague qui porte déjà HIR-10. |
| ↳ | — | **Où** `crates/0-base/axle_hir/src/stamp/pass.rs`. **Preuve** `PassId::<V>` : zéro site pour les douze variantes listées ; l'énumération compte **vingt** variantes (le texte d'origine disait vingt-et-une). **Taille** 12 variantes sur 20. |
| **COH7-2** | S3 | **`Reason` : neuf variantes ne sont produites par aucun site** — `SymbolicLengthGuard`, `ClassInvariant`, `IntrinsicUnchecked`, `ReceiverTypeStaticArray`, `ReceiverTypeDynamicArray`, `ReboundBufferHeader`, `ElementNeedsTeardown`, `NoWriteThroughAndNoEscape`, `WriteOnlyNoRead`. `CallerEntryFact` a désormais un site (`sealed_callees.rs:170`) et sort de la liste. **Sous-constat** : `bounds/relational/trace.rs` écrit `Applied(Reason::RelationalUpperAndLower)` quelle que soit la prémisse ; `Verdict` ne porte pas la source de la preuve. | Même bloqueur que COH7-1 (index serde positionnel sur le fil). Préalable : faire remonter la source de la preuve jusqu'au verdict. |
| ↳ | — | **Où** `crates/0-base/axle_hir/src/stamp/reason.rs`, `crates/2-sema/axle_sema/src/hir_analyses/bounds/relational/trace.rs`. **Preuve** `grep -rnw` : une occurrence (la définition) pour chacune des neuf. **Taille** 9 variantes sans site (sur l'énumération courante). |
| **K2-1** | S3 | **Deux marches du même `extends` dans un seul fichier.** `hir_builder/type_def/trait_default.rs:110` (`metadata_default_method_names`) et `:294` (`find_metadata_default_export`) parcourent le même graphe en LIFO avec `visited`. La première **élague** les traits présents dans l'AST (`ast_traits`), la seconde non : la différence de corps n'est pas que de forme. | **reporté** — le contrat d'ordre des graines est pinné par un test de diamant ; fusionner demande de porter `ast_traits` dans la seconde. Une vague avec build. |
| ↳ | — | **Où** `crates/2-sema/axle_sema/src/hir_builder/type_def/trait_default.rs:110,294`. **Preuve** `stack.pop()` aux lignes `:124` et `:305`. **Taille** 2 marches. |
| **K2-2** | S3 | **Une marche post-ordre sans foyer noyau.** `hir_codegen/types/decl_types.rs:140-196` (`body_order`/`visit_body`) est le **seul** parcours du back end sans primitive noyau : DFS post-ordre sur les arêtes d'enfant inline *et* de payload d'énum, un ensemble `done` + `visiting` à la main. `dataflow::walk_ordered` ne convient pas — il est pré-ordre et **l'ordre y est la réponse**. Ce qui manque est `graph::post_order(nodes, successors) -> Vec<N>` avec une garde de cycle explicite, rapportant un graphe non ordonnable au lieu de tourner. L'enjeu est nommé par le code : un struct opaque « measures zero », donc une arête manquée est une **mauvaise disposition**, pas une erreur de compilation — « the program links and reads garbage ». | **reporté — précédé par un ajout de primitive noyau.** Écrire `graph::post_order` (module + `//!` + garde de cycle + tests) est un lot à part, puis migrer `decl_types.rs`. Ordonné après la primitive, jamais l'inverse. |
| ↳ | — | **Où** `crates/3-codegen/axle_codegen/src/hir_codegen/types/decl_types.rs:139` (`body_order`) et `:152` (`visit_body`). **Preuve** aucun `fn post_order` dans `crates/*/*/src`. **Taille** 1 parcours manuel. |
**Perte de source, assumée et bornée.** Les constats `F3`…`V4` venaient d'agents
`coherence`, qui sont en **lecture seule** : leur rapport n'existait que dans un
hand-back et n'avait **jamais touché le disque**. Le one-liner de ces lignes était
donc tout ce qui survivait du constat. Conséquence pour tout lot écrit sur l'un
d'eux : il doit **d'abord re-établir le fait depuis le code** et le dire dans son
rapport — jamais inventer un foyer pour « faire le lot ». C'est la règle du
dossier `audit/` (« un constat qui ne vit que dans une fiche est un constat
perdu ») retournée contre nous.

La dette est en voie d'être soldée, et par le verdict, pas par la confiance :
**F3** dissous (le doc nommait déjà les deux pilotes et leurs bloqueurs),
**F4** réfuté par un contre-exemple (deux questions, pas un même fait),
**F6** réfuté par un contre-exemple (l'entrée ⊥, ci-dessus),
**V4** écarté (le type ne porte pas de position : c'est la porte d'apply qui la
choisit, et le seul indice nu est validé contre l'arité). Quatre one-liners,
quatre verdicts écrits sur disque — **la dette est soldée**, et aucun des quatre
n'a coûté une ligne de `crates/`.

### Écartés, assumés

Par `@arch`, explicitement : `axle_sema/src/tests/` (27 plats) et
`axle_codegen_kernel/src/tests/` (30) — des tests, un regroupement coûte des
chemins pour un gain de lecture faible · `axle_sema/src/error/msg/` (22) — surface
homogène de **tables de messages**, pas un mélange · `axle_hir/src/{expr,ty}`,
`verdict/`, `tables/` — cohérents ou déjà subdivisés · `axle_codegen/src/labels/`
— **table pure**, modèle cité, pas un défaut de dossier plat · `hir_builder/` —
déjà largement subdivisé, gain marginal · `TBL-2` (`HirProgram` porte sa table de
faits dans `program/mod.rs`) — **allowlisté explicitement**, « one documented field
per analysis result, no cohesion split » ; découper irait contre la constitution.

**Deux faux constats d'audit, écartés après lecture** — consignés pour n'être
pas redécouverts :

- **SAFE-01** — « `read/program.rs` re-dérive `proven_count_ceiling` / `count_is_nonneg` d'un `Interval` brut, donc codegen décide. » **Faux** : `read/program.rs` **est** la surface de lecture, la règle porte sur les lowerers qui ne l'atteignent pas. Le doc du lecteur argumente déjà pourquoi le plafond vit dans `HirProgram::nonneg_values` (une seconde copie sur le nœud « serait un canal de dérive ») et pourquoi `Interval::Empty` (⊥, inatteignable) n'est pas une borne.
- **SAFE-05** — même forme, même fichier, même verdict. Un `&mut` sur `HirProgram` ne se prend pas depuis un lecteur : la question « qui écrit ce fait » se répond par la passe `hir_analyses` qui le stamp, jamais par le lecteur qui le relit.

**Un troisième dossier plat, écarté à la mesure — le vocabulaire de visibilité
*est* la famille.**

- **`hir_passes/memory/drop_insertion/`** (37 fichiers `.rs`, 7 915 lignes, zéro
  sous-dossier — la plus grosse pile plate d'`axle_sema`, et **absente du ledger**
  avant d'être instruite). Écarté, pour trois raisons dont la troisième est
  décisive. (1) **Le critère ne donne aucune famille** : le `//!` de `mod.rs`
  nomme lui-même ses trois groupes — *tables de faits (emprunt partagé)*,
  *marche par fonction*, *`release`* — et ce sont les **phases de la passe**, pas
  des construits du langage ; le construit (l'ownership) a déjà son foyer, qui est
  `memory/`. (2) Le découpage crédible (`facts/` + `walk/` + `release/`) sort
  chaque item frontalier de portée. (3) **La mesure qui tranche** : le dossier
  porte **211 `pub(super)` pour un seul `pub(crate)`** — dans un module plat,
  `pub(super)` veut dire « toute la famille », et `walker.rs`, le hub, en porte
  **39** à lui seul. La platitude n'est donc pas un défaut de rangement : c'est
  l'écriture d'une famille qui *est* une seule unité de visibilité. Un `facts/` +
  `walk/` demanderait de réécrire une centaine de sites en
  `pub(in crate::hir_passes::memory::drop_insertion)` — **sans build pour voir le
  rouge**, ce que la présente vague s'interdit. Surfaces hors crate vérifiées :
  `check_release_filed_through_one_door.sh` (constantes de porte),
  `tree.md` (bloc généré et gaté), deux citations de module d'`axle_doccheck`.
  **Le jour où il rouvre, il rouvre avec un build et un découpage par phases
  assumé** — jamais à l'aveugle.

**Deux dossiers plats de plus, écartés le 2026-10-01 — le critère survivant les
refuse, et pour deux raisons différentes.**

- **`hir_builder/stdlib_class/`** (15 fichiers à la racine + `instantiate/` 19,
  6 770 lignes — le deuxième plus gros dossier plat d'`axle_sema`). Écarté sur
  quatre faits lus : (1) **les trois circuits ne partitionnent aucun fichier** —
  le `//!` énonce « throwable / native handle / regular heap class », mais ils
  sont *entrelacés* : `register.rs` porte à lui seul les quatre formes de
  constructeur, `synthesize.rs` choisit entre les trois, `native_fn.rs` sert
  handle **et** regular ; un dossier par circuit demanderait de découper des
  **fichiers** ; (2) le seul axe restant (synthèse vs instanciation) est une
  **phase** de la passe, pas un construit du langage compilé — la colonne ❌ de
  CONV-018, que le critère refuse ; la moitié instanciation est d'ailleurs déjà
  isolée et la moitié synthèse *est* la racine ; (3) la décomposition est
  **documentée** (`sema/lowering/stdlib-class-synthesis.md` ouvre sur « Split
  into role-specific sub-modules » et donne la raison d'être de chaque fichier) ;
  (4) le seul regroupement à saveur de construit (`class/` pour 9 fichiers)
  serait déséquilibré (9/2/1/1/1), au nom redondant (`stdlib_class/class/`), pour
  ~40 `pub(super)` réécrits et zéro gain de lecture. Les trois pièges ont été
  tranchés **par les appels croisés** et non à l'intuition : `generic_template` /
  `body_remap` servent l'instanciation mais appartiennent à la synthèse, preuve
  que leurs seuls appelants sont `synthesize.rs:346` et `register_methods.rs:88`
  et qu'`instantiate/` ne les nomme que dans un commentaire.
- **`axle_codegen/src/hir_codegen/builder`-like : l'entrée FLAT-7 reste dissoute**
  (voir la ligne FLAT-7 ci-dessus) — les deux seuls dossiers plats restants du
  périmètre sont donc écartés, et il n'y a **plus de lot de rangement à
  mandater**.

**Un défaut documentaire trouvé par le lot écarté, et corrigé** :
`sema/lowering/stdlib-class-synthesis.md` listait **11 des 19** fichiers
d'`instantiate/` et omettait `synthesize_const.rs` — huit fichiers manquants sur
une liste écrite à la main. `axle_doccheck` ne peut pas le voir : il vérifie que
les chemins **cités** résolvent, jamais qu'une liste est **complète**. La page
porte maintenant la liste complète **et** déclare que l'**inventaire** régénéré
et gaté est le bloc `stdlib_class/` de `tree.md` — le canal de dérive est fermé,
un fichier ajouté et non listé se fait attraper par le gate, pas par un lecteur.

**Un troisième, sur le vocabulaire des `//!`** — même forme : un écart mesuré, un
verdict de *ne pas unifier*.

- **Les deux titres « rôle »** — `//! # Role` (17 fichiers) contre
  `//! # Pipeline role` (46). Ce n'est **pas** de la redite : les 17 sont dans
  `axle_sema_kernel`, et treize d'entre eux dans un seul dossier. Un noyau n'est
  pas une étape du pipeline — `ARCHITECTURE.md` (R-01…R-09) place le noyau
  *sous* le pipeline — et `axle_codegen_kernel` va plus loin en n'employant aucun
  des deux titres, seulement des titres argumentatifs. Unifier effacerait la
  seule marque textuelle qui dit « ce fichier n'est pas une passe ». Le vrai
  outlier est l'unique `//! # Role in the pipeline` du noyau : il nomme
  lui-même sa différence, donc il reste aussi. **Ne pas retoucher.**

**Portes du noyau trouvées mais non adoptables en l'état** — le constat est
mesuré, le verdict est de laisser la boucle locale. Consigné pour ne pas être
re-mesuré :

- **`gfp::refine_greatest_fixpoint_batch`** face à `local_nullability.rs:109` et
  `param_nullability.rs:80`. Les deux montent un plus-grand-point-fixe sur un
  `HashSet` **creux** (`LocalId`, `(FunctionId, usize)`), quand la porte indexe un
  `Vec<bool>` **dense** `0..n`. L'adopter demande une projection de clés (un
  `Vec` de candidats + une reconstruction d'`HashSet` par tour) : plus de lignes
  et plus d'indirection que les six lignes de `retain` qu'elle remplacerait. La
  terminaison n'est pas en cause — l'ensemble ne fait que rétrécir, borné par sa
  taille.
- **`dataflow::grow_fixpoint`** face à `synth_dtor/mod.rs:156` et `:181`. La
  porte part de l'ensemble **vide** ; les deux sites ont besoin d'un ensemble
  **amorcé** (un `owns_heap` déjà peuplé, un `explicit ∪ owns_heap`). Son
  pendant `propagate` prend bien des `seeds`, mais il propage vers l'avant : il
  faudrait inverser `value_fields` / `bases` en carte d'enfants, soit une carte
  de plus pour deux boucles de quatre lignes.
- **La descente transitive `extends`** de `trait_default.rs:110-145` et
  `:294-325` — deux copies d'une même relation dans un fichier. Leurs corps
  diffèrent pourtant sur un point réel : la première **élague** les traits
  présents dans l'AST, la seconde marche tout. Les fondre demande un
  `walk_trait_closure(ctx, noms, impl FnMut(&TraitExport) -> ControlFlow)` : de
  la machinerie générique et un `ControlFlow` pour deux appelants, contre deux
  boucles lisibles. À reprendre le jour où un troisième appelant arrive.

Le défaut que cette passe a réellement trouvé — `returns_fresh.rs:89`, une
montée vers un point fixe **sans plafond**, donc un compilateur figé sans
diagnostic sur une étape non convergente — est corrigé : la porte
`dataflow::iterate_to_fixpoint` possède le plafond et le drapeau `converged`,
et le run tronqué est **gardé** (`widened`, comme `dce`) parce qu'une montée
tronquée a prouvé moins, jamais inventé.

### Drapeaux indépendants

| Id | Localisation | Ce que c'est |
|---|---|---|
| **ALLOWLIST** | `crates/7-dev/axle_internal_lint/src/passes/file_length.rs` | `schedule.rs` n'est plus dans `ORGANIC` : ce point du drapeau est clos. `async_lowering/segments.rs` est devenu `segments/` (`mod.rs`, `dispatch.rs`). La liste compte **vingt-trois** entrées (le texte disait seize). La règle reste : une entrée qui ne silence rien est reportée — **à reconfirmer** par le lint, pas par lecture. |
| **REF-PATHS** | `file_length.rs` (allowlist) ; `axle_doccheck/src/universe.rs:220,286,304` | Un déménagement **casse ces chemins codés en dur**, et une entrée d'allowlist qui ne silence plus rien est **reportée** : tout lot FLAT traite `file_length.rs` dans le même commit. Vérifié à la source : les trois chemins d'`universe.rs` — `hir_builder/expr/leaves/scoped_path.rs`, `hir_passes/pipeline.rs`, `axle_hir/src/{expr,stmt}/mod.rs` — ne sont sous **aucun** lot FLAT prévu ; le drapeau ne mord que si un lot futur les déplace. |
| ↳ | — | **Où** `crates/7-dev/axle_doccheck/src/universe.rs:220,286,304-305`. **Preuve** les chemins existent : `hir_builder/expr/leaves/scoped_path.rs`, `hir_passes/pipeline.rs`, `axle_hir/src/expr/mod.rs`, `axle_hir/src/stmt/mod.rs`. **Taille** 4 chemins codés en dur. |

---

## 3. Le journal

- **2026-10-01** — **COH5-4 re-établi : le fond tient, la mécanique était fausse,
  et le remède bute sur un contrat écrit — aucun fichier de `crates/` touché par
  ce verdict.** Le dev a remonté l'ordre réel du pipeline depuis
  `pipeline/orchestrate.rs` **et** les deux tables de `transforms_schedule`,
  ordre pinné par `test_pre_check_schedule_order_is_pinned` :
  `const_fold, peephole, abs_idiom, array_idioms, factory_inline, **ctor_inline**,
  escape_analyse, escape_promote`. Le ledger affirmait que les deux builds
  d'`escape/mod.rs` étaient « séparés par le `ctor_inline` qui splice les corps »
  — **c'est l'inverse** : `ctor_inline` les précède tous les deux, et rien ne
  s'intercale entre eux. La conséquence est double, et c'est pour cela que le
  re-établissement valait le coût : (1) la redondance est **réelle** — les deux
  builds rendent la même valeur, puisque `stamp_escapes` n'écrit que `.escape`,
  champ qu'`OwnershipFacts::build` ne lit nulle part ; (2) la preuve que le dev
  apporte est justement celle qui manquait au ledger. Deux corrections de
  comptage au passage : un des « huit sites de production » est un `#[cfg(test)]`,
  et `hir_checks/ownership/mod.rs:24` construit déjà une fois par programme (son
  commentaire le dit). Le remède, lui, n'est pas mécanique : il demande un canal
  d'état entre deux lignes de la table, et les deux formes coûtent — écrire un
  `OwnershipFacts` dans un sink dont le `//!` dit « nothing here is ever written
  back », ou fusionner deux lignes en perdant leurs labels pinnés, leur
  `requires` et leur `on_ran`. **Le jugement à porter est un choix de contrat de
  schedule, pas une correction** : l'entrée reste ouverte avec le bloqueur nommé,
  et se tranche dans une vague avec build. Le `//!` de `retention.rs`, qui
  justifiait le rebuild par cette paire (« `escape` runs twice around it »), est
  corrigé dans le même geste : il nommait une raison fausse.
- **2026-10-01** — **HIR-11 rendu : le quatrième fait à deux porteurs tombe, et
  le bloqueur qu'on lui prêtait n'existe pas.** Le ledger rangeait HIR-11 dans la
  même vague qu'HIR-10 « à cause du schéma ». Vérification faite, **il n'y a pas
  de bloqueur** : `HirProgram` n'est pas sérialisé (`#[derive(Debug, Clone,
  Default)]`, aucun `Serialize`, et son propre commentaire l'affirme), donc le
  retrait d'un champ d'`HirProgram` ne touche pas le fil bincode — c'est
  `HirFunction`, sur le fil, qui portait le bloqueur de HIR-10, et lui seul.
  Les cinq points du constat sont confirmés site par site : le producteur
  (`synth_dtor/mod.rs:280`), la dérivation (`stamp.rs:39-51`, où l'ensemble est
  bien l'**entrée**), le lecteur unique après le stamp (`ctor_inline/mod.rs:100`,
  dont le commentaire énonçait déjà ce que `DtorOrigin::Synthesised(_)` répond) et
  les deux lignes de `fingerprint`. Le remède suit le patron de HIR-09 : le fait
  reste sur le nœud (`ClassFacts::dtor`), la liste des classes synthétisées que
  `stamp_dtor_origins` doit lire vient désormais de `plans`, **localement**, au
  lieu d'être relue sur `program` ; `ctor_inline` lit la **propriété** et non la
  table. Le test qui ne vérifiait que l'accord des deux porteurs est remplacé par
  celui qui garde la seule propriété qui compte encore — le stamp sépare un
  destructeur synthétisé (élidable) d'un destructeur utilisateur (non élidable).
  Deux points **décidés et écrits** par le dev, pas subis : (1) `class_facts()`
  rend `None` pour une exception, donc la porte a été vérifiée iso-comportementale
  pour tout type qu'elle admet — la seule exception sans base est la racine
  `Exception`, dont le champ `message` n'est pas possédé et n'a donc jamais eu de
  plan non plus ; (2) `ClassFacts::dtor` reste écrit par assignation nue dans
  `stamp.rs`, comme `finalization` à côté : **aucun setter CONV-040 n'existe pour
  ce fait**, et en inventer un serait un second sujet hors du remède demandé.
  C'est signalé, pas corrigé.
- **2026-10-01** — **L'axe « architecture de fichiers » est épuisé, et c'est un
  résultat, pas un abandon.** `@arch` instruit les deux dernières piles plates du
  périmètre — `axle_codegen_kernel/src/builder/` (43 fichiers, le lot **FLAT-7**
  du ledger) et `hir_passes/memory/drop_insertion/` (37 fichiers, constat neuf) —
  et **les écarte toutes les deux**, preuves en main.
  `builder` est réfuté par le code *et* par la conception publiée : `mod builder;`
  est **privé**, et le `//!` de racine dit « The root publishes **namespaces, not
  names**… a namespace groups by **job**, not by source file ». La cible du lot
  est donc **déjà réalisée une couche au-dessus** (`types` *est* un namespace,
  `memory.rs` a déjà la couture int/mem, `ops.rs`+`block_ops.rs` la couture
  ctrl), et le critère survivant tranche pareil : le noyau ne nomme aucun type
  Axle (R-09). Le détail qui achève la réfutation est le coût : ~16 `pub(super)`
  à élargir et **zéro `use` à éditer**, le ré-export à plat étant déjà en place —
  or un ré-export sans appelant à éditer **prouve** qu'aucun appelant n'attend ce
  dossier.
  `drop_insertion` est écarté sur la mesure : **211 `pub(super)` pour un seul
  `pub(crate)`**, dont 39 sur le seul `walker.rs`. Dans un module plat `pub(super)`
  signifie « toute la famille » : la platitude n'y est pas un défaut de rangement,
  elle **est** le vocabulaire de visibilité d'une famille qui se lit comme une
  unité. Le découpage crédible (`facts/` + `walk/`) demanderait de réécrire une
  centaine de sites en `pub(in crate::hir_passes::memory::drop_insertion)` — sans
  build pour voir le rouge.
  **Conséquence pour la suite : `@arch` n'a plus de région plate à mandater dans
  les cinq crates.** Les lots FLAT-1…7 sont clos par le verdict : quatre rendus
  (4, 5, 6, et le critère de `hir_checks`), FLAT-1 requalifié puis réfuté,
  FLAT-2 constaté fait, FLAT-7 dissous, `drop_insertion` écarté. Ce qui reste
  ouvert au ledger est d'une **autre nature** — des faits à un seul porteur
  (HIR-10, HIR-11) et des réductions bloquées par le fil serde (COH7-1,
  COH7-2) — donc plus une question de rangement de fichiers.
- **2026-09-30** — **Le dossier `may_throw` disait l'inverse du code, en trois
  endroits.** `@arch` rendu sur **HIR-10**, vérifié site par site par la session :
  le `bool` du nœud **est** la clôture transitive — `may_throw::compute` écrit les
  deux porteurs dans la même boucle, `f.may_throw = set.contains(&f.id)` — mais la
  ligne du ledger lui donnait **un** lecteur quand il en a **six**, et trois
  commentaires affirmaient l'inverse du code : « ne nourrit que le dump de debug »
  (`may_throw.rs:154`), « un ensemble vide ⇒ codegen instrumente tous les appels »
  (`program/mod.rs:235` — or `contains` rend `false`, donc le poll est **sauté** :
  c'est la branche `Err` de la passe qui dit vrai contre son propre doc de champ),
  et « pour un appelant qui n'a pas l'`id` » (`read/function.rs:152` — `HirFunction`
  porte son `id` depuis toujours). C'est le genre de mensonge que la doctrine place
  au-dessus de l'absence : lu avec confiance, il fait conclure à l'envers sur le
  sens du conservatisme. Les trois sont corrigés, plus le doc de champ de
  `HirFunction::may_throw` qui appelait `false` « conservateur » alors que `false`
  est précisément la direction qui **ne** protège pas. Le **retrait** du porteur de
  nœud, lui, est tranché mais **non inscriptible ici** : `HirFunction` est
  sérialisé et `may_throw` occupe une position wire bincode, donc le retrait exige
  un bump de schéma, un re-pin de `ffi_symbols` et un ré-embed de la stdlib —
  l'entrée HIR-10 porte désormais le plan complet et son bloqueur.
**Résumé des lots soldés** (entrées du 29-30 septembre et du 1er octobre dont il ne reste rien d'ouvert ; le détail vit dans l'historique git).

| date | lot | état |
|---|---|---|
| 2026-09-29 | FIND-01/02/04/05/06/09/10/13/14/15, V1/V2/V3/V5, FLAT-4/5/6, ARCH-1, COH5-1/2/3, READ-8, CONV-004, SAMPLE-ORPHELIN, TBA-PARAM-ABI | rendus, vérifiés sur disque |
| 2026-09-29 | F4 (contre-exemple `100 + 100 : i8`), F3, F6, V4, FLAT-1, FLAT-7, ARCH-3 | fermés, verdicts écartés ; `refactor.md` §31 reste ouvert hors de ce fichier |
| 2026-09-29 | `cargo build` sans tests, `schedule.rs` compressé, prompt gravé, redites `BuilderError` | faits |
| 2026-09-30 | seconde porte `iter_user_functions`, titres de section, point fixe sans plafond, dé-verbosité, surface morte, rapport de passes | faits |
| 2026-09-30 | perte de source F3…V4 | fermée |
| 2026-10-01 | HIR-09 (`ctor_inline`) | rendu |

## 4. La refonte de structure — six plans, et ce qui part en lot

**La commande du propriétaire**, verbatim : *« je veux que `@arch` et `@coherence`
lisent les `**/tree.md`, la structure et système de fichiers, et proposent de
**solides refontes d'architecture, re-org, dossiers etc, sans flemmes**, afin de
donner de la **cohérence** aux projets. tous, surtout runtime. »*

**Ce que ça change au régime.** La proportionnalité **classe**, elle ne **rejette**
plus. Les quatre refontes que la vague précédente avait écartées (FLAT-1, FLAT-7,
`drop_insertion/`, `stdlib_class/`) sont **rouvertes** : trois d'entre elles
portaient un **critère faux** (voir §4.1), et la quatrième un **coût faux**
(§4.2). Rouvrir exigeait un argument neuf ; il a été trouvé, et il est écrit ici.

Six agents ont instruit sept aires en binôme — `@arch` pour la cible,
`@coherence` pour l'incohérence. **Ils se sont contredits une fois, et c'est le
binôme qui a tranché** (§4.4).

### 4.1 Le critère survivant était faux — et c'est lui qui avait clos quatre lots

Le ledger portait, depuis FLAT-1, cette phrase : *une famille ne se crée que sur
un **construit du langage compilé**, jamais sur une nature d'analyse.* Elle a
servi à écarter FLAT-1, FLAT-7 et `stdlib_class/`.

**Elle est fausse, et le code la réfute.** `CONV-018` range dans sa colonne ❌
« organisé par **type Rust** » (`structs/`) — une *nature d'analyse* n'y est
**pas** visée. Et `hir_analyses/mod.rs` groupe déjà « by the fact they stamp »
tandis que `hir_passes/mod.rs` range `numeric/`, `nullability/`, `redundancy/`
sous CONV-018 **positif**. Le critère était **plus étroit que la convention
qu'il prétendait appliquer**.

**Ce qui le remplace**, et qui est la grammaire que trois crates partagent déjà :
**un dossier nomme un sujet, et le sujet se dit dans le verbe de la phase** — ce
que la passe **réécrit**, ce que l'analyse **stampe**, ce qu'un module **porte**.
`axle_hir`, `axle_sema` et `axle_codegen` disent la même chose sous trois verbes.
Les « trois grammaires » que la commande supposait sont **une seule**.
Reste à amender CONV-018 et à supprimer la clause du ledger (P1 du plan
`/tmp/reorg_core_arch.md` — **zéro ligne de code**).

### 4.2 `drop_insertion/` : le coût annoncé était faux

Le ledger l'écartait sur « ~100 sites de `pub(super)` à réécrire ». **`pub(super)`
reste correct *à l'intérieur d'un groupe*** : seuls les items qui **franchissent**
la frontière s'élargissent, et leur nombre se dérive avant d'écrire. Le lot passe
donc d'« écarté » à « à faire dans une vague avec build ».

Et pendant ce temps, la mesure a montré que **le plus gros coût annoncé du
chantier est ailleurs, et qu'il est nul** : dans `axle_runtime`, `lib.rs` déclare
chaque module de premier niveau **à la racine** via `#[path]`. Déplacer un fichier
dans un sous-dossier et corriger sa ligne `#[path]` ne change **ni le chemin du
module ni la visibilité d'un item** — `pub(super)` veut dire « depuis la racine »
où que le fichier vive. **Le piège payé deux fois ne mord pas là.** C'est le fait
qui rend la refonte de `runtime` — la priorité du propriétaire — gratuite en
risque.

### 4.3 Les propositions, par aire

**runtime** (plan `/tmp/reorg_runtime_arch.md` + le rapport `@coherence`) —
P0 : **huit dossiers fossiles** de `concurrency/` (leurs noms — `carrier`,
`stack/switch`, `sched`, `task`, `wait`, `blocker`, `channel` — sont la taxonomie
**rejetée** du modèle stackful ; git ne suit pas les dossiers vides, donc ils sont
invisibles dans `git status` et **absents d'un clone**) · P1 : `mem/` de tiroir à
taxonomie — `mem/{shared,recycle,heap,stats}/`, et `lazy_slot.rs` +
`thread_teardown.rs` **remontent à la racine** parce qu'ils ne sont pas de la
mémoire · P2 : `concurrency/` — `coro/` absorbe ses trois orphelins, `thread/` et
`event_loop/` séparent les deux mondes · P4 : `mutex.rs` → `synchronized.rs` (deux
homonymes dans la même aire) · P5 : **sept `pub mod` vestigiaux** (`global_alloc`,
`shared_cache`, `shared_obj`, `spawn_args`, `printf`, `axle_native_lang`,
`profile`) — un `#[no_mangle]` garde sa liaison dans un module privé.

**État sur l'arbre.** P1 : `mem/{arena,heap,recycle,shared,stats}/` existe ; `lazy_slot.rs` et `thread_teardown.rs` restent à la racine. P0 : les dossiers `concurrency/{carrier,stack,task,wait,blocker,channel}/` contiennent désormais des fichiers, et le constat « dossiers fossiles » est **à reconfirmer**. P4 : `concurrency/synchronized.rs` existe ; `mutex.rs` **à reconfirmer**. P5 **ouvert** : `global_alloc`, `shared_cache`, `shared_obj`, `printf`, `axle_native_lang`, `profile` restent `pub mod` dans `axle_runtime/src/lib.rs`.

**cœur** (plan `/tmp/reorg_core_coherence.md`) — **P1 : `axle_diagnostics` a une
moitié morte.** `Diagnostic`, `Severity`, `DiagResult`, `ErrorCode` ont **zéro
lecteur hors crate** (`Span` en a 545, `SourceId` 17) alors que la crate se
déclare leur SSOT ; le catalogue réel est `axle_sema/src/error/code.rs`. Le
balayage de surface morte du 30/09 ne l'a pas vu **parce qu'il portait sur les six
autres crates** · P2 : rétrécir le `pub` de ce qui a un lecteur · P3 : les
**quatre tables de passes ont trois foyers** (`checks_schedule` sous
`hir_builder/pipeline/`, `transforms_schedule/` sous `hir_passes/`, `schedule.rs`
sous `hir_analyses/`) plus un quatrième pour leur vocabulaire, `pass/`, dont le nom
**collisionne** avec `axle_sema_kernel::pass` · P4 : **un vocabulaire de sujets**
pour les trois arbres — ils divergent aujourd'hui sur les mêmes sujets (mémoire =
`memory`/`ownership`/`mem`, ops = `arithmetic`/`numeric`/`ops`, frontière C =
`abi`/`ffi`, flux = `branch_outline`/`flow`), et deux fichiers sont au mauvais
endroit : une passe de réécriture de **1432 lignes** sous `bounds/relational/`, et
`thread_locality` sous `memory/` · P6 : **`ARCHITECTURE.md` dit « dependencies
always point down », c'est faux** — `axle_common` est la racine et les noyaux sont
*à côté* d'`axle_hir` ; la carte est un **DAG**, pas une pile · P8 : `rmdir
crates/0-base/axle_hir/src/naming/` (vide).

**État sur l'arbre.** P3 **ouvert** : les trois foyers de tables subsistent (`hir_builder/pipeline/checks_schedule.rs`, `hir_passes/transforms_schedule/`, `hir_analyses/schedule.rs`), et `axle_sema/src/pass/` existe toujours. P8 **caduc** : `crates/0-base/axle_hir/src/naming/` n'est pas vide (`handles.rs`). P6 **ouvert** : `ARCHITECTURE.md:48` dit encore « Dependencies always point **down** ». P1 **partiel** : trois fichiers hors `axle_diagnostics` touchent `Severity` ou `DiagResult`.

**périphérie** (plan `/tmp/reorg_periphery_arch.md` + `…_coherence.md`) —
**P2.1 : l'inventaire du stdlib décrit 108 lignes sur 27 641.** `axle/` (17 413
lignes, la surface) et `native/` (10 120, les shims) ne sont dans **aucun**
inventaire, et **`axle/` n'a aucun plafond de taille** — treize modules dépassent
450 lignes, jusqu'à **1315**. (Correction d'une prémisse : `native/` **est** lu,
par le corpus Rust d'`axle_internal_lint` ; le trou est `axle/`.) · P2.3, P3.5,
P4.3 : rétrécir les `pub` morts de trois crates · **le mangle clé sur le dernier
segment de route, pas sur le groupe** — recaser un `.axle` ne bouge aucun symbole,
**renommer son stem les renomme tous** · P4.1 : `axle_fmt/lower/` — le `//!`
déclare quatre tranches, le disque en éclate une sur quatre fichiers plats · P1.2 :
`axle_tls` sous `5-stdlib/` — **écarté** (voir §4.4).

**État sur l'arbre.** P4.1 **partiel** : `crates/6-tools/axle_fmt/src/lower/decls/` et `decls.rs` (344 lignes) cohabitent. P2.1 : l'inventaire du stdlib n'est pas revérifié ici.

**fmt** — aucun déménagement hors P4.1 : la taxonomie `lower/` tient, argumenté.

### 4.4 Le désaccord, et comment il s'est tranché

`@arch` proposait de déplacer `axle_tls` de `5-stdlib/` vers `4-runtime/`, parce
que le registre de documentation le classe déjà sous runtime. **`@coherence` l'a
réfuté, et son argument est meilleur** : la règle réelle est **« un satellite se
range à côté de son principal »**, le principal d'`axle_tls` est `axle_stdlib`
(lié par `axle/net/tls.axle`), et `axle_tls` **n'a aucune arête** vers
`axle_runtime`. Le déplacement **créerait** l'incohérence qu'il prétend réparer.
`axle_reactor`, lui, est bien à côté du sien.

**Et `@coherence` a trouvé une arête cachée, avec sa mesure** :
`axle_stdlib/Cargo.toml` dépend d'`axle_reactor`, et `nm` sur l'archive livrée
montre que **`libaxle_stdlib.a` définit les sept symboles d'`axle_reactor`**,
contient `polling`, et définit des symboles d'`axle_runtime`. L'ordre de link est
`stdlib → runtime → reactor → tls`, donc l'archive du stdlib est **la première** :
pour tout symbole que le runtime définit, c'est sa définition qui gagne. La phrase
de `runtime/tree.md` — « le découpage garde le contenu de chaque crate hors d'un
programme qui ne nomme aucun de ses symboles » — est **fausse pour l'archive du
stdlib**. **Statut : VÉRIFIÉ quant à la mesure, SOUPÇONNÉ quant à la portée** —
l'artefact n'a pas été reconstruit, ce que la vague interdit.

### 4.5 Classement, et ce qui part en `@dev` d'abord

| Rang | Lot | Risque | Build ? |
|---|---|---|---|
| 1 | **P2.1** inventorier `axle/` + `native/` | faible | non |
| 2 | **P1** `axle_diagnostics` : la moitié morte | faible | non |
| 3 | **P2.3 / P3.5 / P4.3** rétrécir les `pub` morts | très faible, mais invisible sans build | non |
| 4 | **P0/P8** les dossiers fossiles | nul | non |
| 5 | **P3.4** `PATH_SEP`/`USE_PREFIX` à leur foyer | quasi nul | non |
| 6 | **P6 / P1** la doctrine : la grammaire, le DAG, CONV-018 | nul | non |
| 7 | **P4.1** `lower/decls/` | faible | non |
| 8 | **P1/P2 runtime** `concurrency/` + `mem/` | **nul** (le fait `#[path]`) | non |
| 9 | `mutex` → `synchronized`, les `pub` vestigiaux | faible, non prouvable ici | oui |
| 10 | **P4** le vocabulaire des trois arbres · **drop_insertion** · `stdlib_class/` | moyen à élevé | oui |

**Les huit premiers sont partis en `@dev` le jour même**, en parallèle et sur des
fichiers disjoints. Les deux derniers attendent une vague **avec build** : leur
rouge est un `pub(super)` rétréci ou un `E0603`, que rien ici ne peut observer.

---

## 5. Hors périmètre, explicitement

- **`axle_runtime` / `axle_stdlib`** — bloc 3 du prompt d'origine (§0.4), tenu de
  côté pour un chantier suivant.
- **Le bump v0.14.1** — appliqué (manifeste, `CHANGELOG.md`, badge `README.md`),
  **non commité**, et la définition-de-fini n'a jamais tourné dessus. Le pointeur
  de sous-module `tests/programs/smalt` est aussi non commité.

---

## 6. Le régime de travail, posé par le propriétaire

> **Il annule la doctrine de définition-de-fini qui figurait plus haut. Ne se
> réécrit pas.**

```
et je te demanderai aussi de commit proprement par thématique en amont et push en
amont, car je vais m'absenter, je veux que tu continue en autonomie, tu peux
relancer des agents coherence quand tu as écoulé des faits. ne lance pas de cargo
test on s'en branle. à la limite un cargo build à chaque fin de longue vague, le
but est de pas perdre de temps et de ne pas crash l'IDE. j'insiste pour que tu push .
```

Ce que ça change, concrètement :

1. **`cargo test` ne tourne pas.** Ni la suite complète, ni `axle_cli --test
   integration`, ni un filtre. La validation par les échantillons est
   **suspendue** : le contrat des `tests/samples/` reste la référence de
   conception, mais plus personne ne l'exécute pendant ce chantier.
2. **Un `cargo build` au plus, en fin de longue vague** — pas à chaque lot. C'est
   le seul filet, il est explicitement facultatif, et il sert à ne pas pousser un
   arbre qui ne compile pas du tout.
3. **Commit par thématique + push** à chaque fin de vague. Le travail ne doit pas
   rester dans l'arbre : le propriétaire s'absente.
4. **Les agents `coherence` se relancent au fur et à mesure que les faits
   s'écoulent** — le goulot n'est pas la capacité d'analyse mais la nôtre à
   écouler les constats (`axle_codegen` est en cours, #4).
5. Les preuves rouges demandées par les devs (`@guard`) **ne sont plus le
   critère d'acceptation** : un lot est rendu quand le code est écrit et les
   docs suivies, pas quand la commande a tourné. Ce qui reste, c'est la preuve
   **par lecture** — et la suppression, elle, reste prouvée par le compilateur
   chaque fois qu'un `build` tourne.

---

## 7. Trouvailles hors lot

### CONTRACT-PURITY-1 — la table des attributs runtime n'est liée au runtime que pour deux colonnes 🟡

`runtime_attrs::catalogue::CATALOG` est une assertion **tenue à la main** sur des
corps d'une autre crate : chaque ligne déclare ce qu'un symbole runtime est
(`nounwind`, `returns_noalias`, `nofree`, `nosync`, `willreturn`, `cold`,
`speculatable`, `noinline`, `allocsize`, `allockind`, `alloc_family`,
`memory(...)`). Une ligne qui ment est une ligne que LLVM croit — un
`memory(none)` faux laisse hoister un load par-dessus un appel qui a écrit, un
`willreturn` faux laisse supposer qu'un appel revient — et aucun test de la suite
ne rougit.

La passe `axle_internal_lint` `runtime-attr-claim` (avec sa moitié
`runtime_attr_bodies`) vient d'être écrite : elle lie **deux** colonnes à
l'implémentation — un `memory(none)` dont le corps atteint un `static`, un
`willreturn` dont le corps appelle une valeur qu'on lui a passée. Les autres
colonnes (`nounwind`, `nofree`, `nosync`, `speculatable`, `returns_noalias`, et
les trois de forme `alloc*`) restent des affirmations qu'aucune passe ne confronte
au corps — le `//!` du catalogue le dit d'ailleurs lui-même (« The rest no gate
decides »). Ne pas rouvrir la question comme violation de CONV-001 : la table
décrit la bibliothèque runtime gelée et libc, pas un fait par programme
(`refactor.md` §6.7 le tranche) — le sujet ici est **la couverture du gate**, pas
la clé par nom.

**Ce qui fermerait le trou** : étendre `runtime-attr-claim` aux colonnes qu'un
arbre syntaxique peut décider (un `nofree` / `nosync` / `speculatable` faux se lit
dans les appels du corps), ou décider lesquelles sont hors de portée d'une lecture
de source et le dire dans le `//!`. Le catalogue nomme déjà les deux formes que la
passe ne sait pas lire (un appel à travers une impl de `Drop`, un symbole qu'aucune
fonction du runtime ne définit).

**Garde** : une fixture `tests/passes.rs` par colonne ajoutée, la rejetée et
l'acceptée.

### CONTRACT-INLINE-1 — `InlineHint::Always` : un commentaire périmé, et un fait tenu sans garde côté codegen 🟡

Deux résidus, même sujet.

1. **Le doc de la variante cite une règle qui n'existe plus.**
   `program/model/function.rs:668-669` décrit `InlineHint::Always` comme « body
   is a single trivial expression, must inline regardless of opt level (the
   `is_trivial` rule) ». Or il n'y a plus de reconnaissance de forme : le module
   d'`inline_decision` dit lui-même « There is no shape recognition », et le
   niveau se décide sur `INLINE_ALWAYS_STMT_THRESHOLD` + le budget de croissance,
   pas sur `is_trivial`. Le commentaire ment sur les deux points.
2. **« `Always` ⇒ non-récursif » n'est tenu qu'en sema.**
   `alwaysinline` sur une fonction récursive est une **erreur dure** de LLVM.
   `inline_decision` exclut les membres d'un cycle d'appel (`unfoldable`), mais
   côté codegen `optimization/attrs/inline_hint.rs` ne fait que mapper
   `Always → Alwaysinline` — aucune défense. C'est conforme à CONV-001 (le fait
   est le stamp), sauf que la garantie est un fait que seule la passe amont
   tient : une régression de son garde-cycle ne donne pas un diagnostic mais un
   échec de `module.verify()`.

**Ce qui fermerait le (1)** : réécrire le doc sur la règle réelle (seuil de
comptage + budget), sans `is_trivial`. **Pour le (2)** : soit un `debug_assert`
côté codegen (le slot ne doit pas être sur un cycle), soit assumer explicitement
le contrat. Valeur faible ; à prendre avec la prochaine retouche du niveau.
