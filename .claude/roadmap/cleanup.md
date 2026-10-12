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
| dev · V2 | `axle_codegen/src/labels.rs`, `hir_codegen/builtins/bits.rs` | oui | **rendu** |
| dev · FLAT-4+TBL-1 | `axle_hir/src/program/` → `{model,query,facts,mint}/`, `tables/intrinsics.rs` | oui | en vol |
| dev · F4 | `axle_sema/src/hir_builder/int_eval/`, `axle_hir_facts/src/int/` | oui | **rendu — constat réfuté** |
| dev · FLAT-5 | `axle_codegen/src/hir_codegen/ctx/` → `ctx/cache/` | oui | **rendu** |
| dev · F1/F2/F5/F7 | `axle_sema_kernel/src/{bounds,interval/dataflow}`, `hir_builder/bounds/mod.rs`, `hir_checks/ownership/flow/walk/branches.rs` | oui | en vol |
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
| **HIR-07** | — | **Écarté — le constat invoque la mauvaise règle, et le remède coûte.** CONV-015 vise le `bool` **positionnel** à l'appel (`emit(x, true, false)`) ; `inclusive` est un **champ nommé** d'un payload, et le lecteur a déjà le mot sous les yeux. Aucune signature ne porte deux `bool` — `const_trip_count(lo, hi, inclusive)`, `is_profitable_trip(lo, hi, inclusive, lanes)` — donc la classe de bug que la règle ferme (inversion de deux drapeaux) est structurellement absente. Enfin `HirRangeBinary` est **sérialisé dans `stdlib_meta.bin`** : changer le type du champ invalide les blobs embarqués, contre un gain nul. ~225 sites liraient le même fait en plus long. | — |
| **FLAT-1** | S2 | `hir_analyses/` **49 fichiers plats** de six natures, à côté de 19 sous-dossiers du même domaine → `effects/`, `numeric/`, `memory/`, `inline/`, `class/`. Le plus gros gain structurel du dépôt ; ~35 déplacements. | **Écarté — les deux formes du constat sont réfutées depuis le code, aucun fichier touché.** La prémisse tombe à la mesure, déjà consignée en COH5-5 : les trois paires `x.rs` + `x/` (`bounds_dom`, `buf_count`, `len_source`) sont l'**idiome module-racine** de Rust, et les fichiers plats privés sont des **mécanismes partagés** (`call_graph`, `div_facts`, `nonneg_facts`, `return_summary`, …), pas des passes mal rangées. La requalification ne tient pas davantage, et c'est la lecture des cinq sites qui le tranche : `nonneg_facts.rs` **est déjà** le vocabulaire unique — les trois prédicats `interval_proves_nonneg` / `interval_proves_positive` / `interval_fits_index`, ses `SRC_*`, `term_key`, `literal_proves_nonneg` — et les sites que COH5-5 nomme en sont les **lecteurs** (`positive_range.rs:60`, `malloc_check_downgrade.rs:38`, `range/eval.rs:36`, `relational/nonneg.rs:70`), chacun portant une prémisse **différente** ; le `//!` du module argumente déjà pourquoi l'argument anti-débordement reste dans la **règle de dépôt** et jamais dans le lecteur. Les consolider sortirait chaque prémisse de la passe qui la prouve, et un `nonneg/` resterait de toute façon à côté de `index_signedness/nonneg.rs` — exactement le « deux niveaux » que la ligne appelle pire qu'aujourd'hui. Enfin les cibles (`effects/`, `numeric/`, `inline/`, `class/`) sont des **natures d'analyse**, la forme que CONV-018 range dans sa colonne ❌. **Le critère qui survit** : une famille ne se crée que sur un **construit du langage compilé** (`mem/`, `loops/`, `exceptions/`), jamais sur une nature d'analyse — à poser avant d'exécuter FLAT-2 et FLAT-7. |
| **FLAT-7** | S3 | **Dissous — la prémisse est réfutée par le code *et* par la conception publiée du noyau.** `builder` est **privé** (`axle_codegen_kernel/src/lib.rs` : `mod builder;`), et le `//!` de racine dit lui-même « The root publishes **namespaces, not names**… A namespace groups by **job**, not by source file: a file is one responsibility under a line cap, which makes `builder/` two dozen of them — a distinction no caller has a use for. » La cible du lot est donc **déjà réalisée une couche au-dessus** : `types` **est** un namespace, `builder/memory.rs` écrit « Split from `super::ops`… The line is what the operation *touches* » (ligne int/mem), `block_ops.rs` + `ops.rs` (ligne ctrl). Le critère survivant tranche dans le même sens : le noyau **ne nomme aucun type Axle** (R-09), ses catégories sont des natures d'op LLVM, pas des construits du langage compilé. Un dossier y créerait un second foyer pour un fait qui en a déjà un — ce que la doctrine point 3 interdit. | **écarté — plan `@arch` du 2026-10-01, aucun fichier touché.** Le coût technique aurait été faible (~16 `pub(super)` à élargir, ré-export à plat déjà en place donc zéro `use` à éditer) : c'est précisément ce qui achève la réfutation — un ré-export sans appelant à éditer prouve qu'aucun appelant n'attend ce dossier. |
| **F3** | S2 | **Re-établi depuis le code : le compte est faux, et le doc les nomme déjà.** `git grep -ln "StructuredBuilder\|BuiltCfg" -- crates` rend, hors du noyau et hors `cfg/descent.rs` : `bounds_redundancy/scan.rs` et `relational/cfg.rs` (+ `cfg/wire.rs`). Le seul autre candidat, `drop_insertion/local_cfg.rs`, **consomme** la descente — son `//!` écrit « The wiring is `axle_hir_facts::cfg::descent` » ; il fournit la charge par nœud et l'ensemble de refus, pas le graphe. Le `//!` de `descent.rs` nomme les deux qui pilotent le `StructuredBuilder` elles-mêmes **et** ce qui bloque chacune (« la première marche le corps deux fois et apparie les marches par numéro de séquence ; la seconde a besoin de savoir *quelle* branche de garde un nœud synthétique est »). Un troisième foyer n'existe pas. | **constat dissous — rien à écrire.** Le doc est déjà complet ; la ligne ne survivait que parce que son auteur (agent `coherence`, lecture seule) n'avait jamais touché le disque. |
| **F4** | S2 | Deux évaluateurs de constantes pour un même fait. | **rendu — CONSTAT FAUX, aucun fichier touché.** Les deux répondent à deux questions, prouvé par contre-exemple et non par argument : sur `let x : i8 = 100 + 100;`, `int_eval::try_eval` rend `Some(200)` (valeur de tête **non** vérifiée — c'est ce qu'exige E0001, verrouillé par le sample `literal_arith_overflow`) tandis que `int::const_eval::const_int` rend `Some(-56)` (la valeur **registre**, wrap compris, dont les lecteurs de dimensionnement ont besoin). Différences réelles et délibérées : domaine (`const_int` lit `Global` et `Cast`, `try_eval` n'a pas de paramètre `globals`), conservatisme **opposé** sur ⊥, lecteurs disjoints. Unifier ferait tomber E0001 d'un côté, priverait les lecteurs mémoire de l'autre. `axle_hir_facts/README.md:199` énonçait déjà la règle d'appartenance. |
| ↳ | — | **Ce que ce lot ne tranche pas.** La question de `refactor.md` §31 (« le pliage doit-il descendre dans `axle_hir_facts`, la politique restant un paramètre d'appelant ? ») est **adjacente, pas identique** : le contre-exemple ci-dessus est un argument *contre* la proposition (le pliage ne se détache pas de sa politique puisqu'elle détermine la valeur), mais rien n'a été décidé ni écrit sur ce rangement. §31 reste **ouvert et intact** — le ledger ne se touche pas pour un fait qu'on n'a pas corrigé. |
| **F6** | S3 | **`IntRange` n'est pas une seconde représentation d'`Interval` — c'est le porteur de la convention semi-ouverte.** `IntRange` (`hir_builder/bounds/scope.rs:69`) tient `[lo, hi[` (« Exclusive on `hi` to match the `0..n` for-of convention », `:63-64`) et **pas de ⊥** ; `Interval` du noyau (`axle_sema_kernel/src/interval/mod.rs:37-42`) est **fermé**, avec `NEG_INF`/`POS_INF` pour sentinelles. La conversion est **totale et inverse sur tout non-⊥** (`to_interval`/`from_interval`, `scope.rs:108-136`), et le juge du noyau parle déjà la même langue que le type : `window_standing(lo, hi, len)` prend exactement deux `Option<i128>` (`axle_sema_kernel/src/bounds/window.rs:47`, un seul appelant `bounds/mod.rs:171`), et E0293 s'affiche `range [{lo}..{hi}[` (`error/msg/bounds.rs:13`). | **rendu — CONSTAT RÉFUTÉ, aucun fichier touché.** Le contre-exemple, au sens F4, est l'entrée ⊥ : sur `i >= 10 && i < 5` le domaine tient `Interval::Empty` quand le scope tient `IntRange::unknown()` — réponse **pinnée** par `test_propagate_contradictory_constraints_yields_empty_range` (`bounds/propagate.rs:365`), `from_interval` repliant ⊥ **par choix écrit** (« an unreachable state is not a bound », `scope.rs:119-122`). Une borne ne se dit pas d'un point inatteignable ; un ensemble si. **Irremplaçable** : sur `arr[x]` (`x: i32` non borné, `arr: i32[4]`), `{None,None}` rend `Unknown` (`window.rs:48-50`) donc `Checked` — la garde runtime, correcte ; nu, `Interval::top()` (`{NEG_INF,POS_INF}`) rendrait `PastBound`, soit **E0293 sur un accès valide**. Le repli ne supprime pas la traduction, il **déplace** le `-1` de `scope.rs:110` dans le noyau et/ou chez les producteurs (`loops.rs:242` le calcule déjà par `checked_add(1)`), exige une logique de sentinelle au juge, et re-dérive l'invariant « `range_of` rend `Some` ⇒ quelque chose est su » (`scope.rs:207-214`, `var_decl.rs:139`) — **pas** « sûr par construction ». L'inférence tourne d'ailleurs déjà entièrement dans `Interval` (`infer.rs:65-100`) ; `IntRange` n'en est que le stockage et l'argument du juge, et son `exact` est `#[cfg(test)]`-seul (`scope.rs:78`). |
| ↳ | — | **Deux désaccords doc/code repérés en chemin — tous deux corrigés, du côté du code.** (1) `from_interval`'s doc (`scope.rs:118-122`) annonçait **deux** dégradations vers `unknown` — ⊥ **et** un point hors `i64` — alors que le code n'en implémente qu'une : `lo` et `hi` sortent tels quels, et `propagate.rs:263` / `scope.rs:290` **pinnent** un endpoint `i64::MAX` préservé, ce qui tranche. (2) `.claude/docs/sema/typing/bounds-analysis.md:3` écrivait « infers `[lo, hi]` ranges » — fermé — quand le type est semi-ouvert et que la page se contredisait elle-même à `:55`. La page dit maintenant la convention et le seul point où elle rencontre le domaine fermé du noyau ; la ligne `x & C` est repassée en `[0, C+1)`, la traduction exacte que `from_interval` produit. | « a page that contradicts the code is a bug in one of them » : ici c'est la prose qui avait tort dans les deux cas, et la preuve est un test existant, pas une préférence. |
| **V4** | S3 | **`AttrKind` ne porte aucune position.** 17 variantes *unit* (`attributes/kind.rs:39-84`) — aucun payload, aucun champ. La position est le **choix compile-time de la porte d'apply**, et son `//!` le dit (`kind.rs:32-38` : « the same `AttrKind` is legal on a function, a parameter, a return slot or a call site — the position is chosen by *which* apply function receives it ») : `apply_fn_attr` → `AttributeLoc::Function` (`declare.rs:22-25`), `apply_param_attr(…, param_idx)` → `AttributeLoc::Param` (`:79-86`), `apply_return_attr` → `AttributeLoc::Return` (`:131-138`). La seule *valeur* positionnelle du périmètre est l'indice de paramètre LLVM, `pub slot: u32` (`attr_plan.rs:99`). | **écarté — constat re-établi depuis le code, aucun fichier touché.** Lu littéralement sur `AttrKind` le constat est faux ; lu comme « l'indice nu devrait être un type », il est réfuté par quatre faits de disque : (1) aucune règle ne le couvre — CONV-016 vise l'échange silencieux de deux ids **interchangeables**, or le slot est **validé contre l'arité** avant tout attach (`attr_plan.rs:312-319`, `SLOT_PAST_ARITY` `:38-42`) et aucun second id de même espèce ne vit à côté de lui : un newtype serait une **invention**, pas l'application d'une règle ; (2) l'idiome du noyau L0 est l'indice nu (`builder/symbol.rs` `param(index: u32)`, `repr_kinds.rs` `field(index: u32)`, `layout.rs` `offset_of_element(idx: u32)`) — newtyper le seul slot attrs ferait une île dans la couche ; (3) LLVM porte l'indice nu et le plan est délibérément « a vocabulary of LLVM, not source-language facts » (`attr_plan.rs:25-27`, R-09) : passer à `ParamId` serait **faux**, `attr_plan.rs:96-98` exigeant l'indice déjà résolu en numérotation du callee ; (4) le seul site à risque d'inversion est ordre-indépendant — `memcpy_inline.rs:111-112` attache `align` aux slots 0 **et** 1 avec **la même valeur**, et `memset_inline.rs:93` n'a qu'un opérande pointeur. Le couple qui voyage ensemble (`allocsize`) est **déjà** `AllocSizePlan` (`attr_plan.rs:56-91`) : CONV-014 est appliquée. |
| **HIR-10** | S3 | **`may_throw` a deux porteurs pour un même fait ; le porteur de nœud part.** `may_throw::compute` écrit les deux dans une seule boucle (`may_throw.rs:160-163`) : `HirProgram::may_throw: HashSet<FunctionId>` (la clôture transitive) et `HirFunction::may_throw: bool`. **La liste de lecteurs de l'entrée était fausse** — le `bool` a **six** lecteurs de production, pas un : `return_attrs.rs:68` (codegen), `ctor_init.rs:101` (garde le memset du ctor), `branch_outline/pass.rs:47` (candidat au découpage), `branch_outline/region.rs:224`, `hir_dump/mod.rs:256`, `axle_mcp/{facts.rs:39,hir.rs:145}`. Trois commentaires disaient l'inverse du code et sont corrigés (commit dédié) : `may_throw.rs:154` (« ne nourrit que le dump de debug »), `program/mod.rs:235` (« un ensemble vide ⇒ codegen instrumente tous les appels » — c'est l'inverse : `contains` rend `false`, donc le poll est **sauté**), `read/function.rs:152` (« un appelant qui n'a pas l'`id` » — `HirFunction` porte son `id`). Le risque de divergence est réel mais **latent** : `push_function` (`program/mod.rs:752`) réattribue l'`id` d'une copie tandis qu'elle garde le `bool` de sa source (`method_clone.rs:137`, `generic_template.rs:58`, `free_fn.rs:162`) — aucun cas observé, `compute` étant la ligne 0 de la table d'analyses. | **verdict `@arch` : la table reste, le `bool` du nœud part.** Le coût est le bloqueur : `HirFunction` **est sérialisé** (`HirFunctionExport::generic_body`, `HirTraitMethodExport::default_body`) et `may_throw` porte `#[serde(default)]`, pas `skip` — bincode étant positionnel, le retrait **décale la suite wire** et exige `CURRENT_SCHEMA_VERSION` 52→53, une entrée `METADATA_VERSIONS.md`, le re-pin de `ffi_symbols.rs` (`:465-466`, `:507`) et un **ré-embed du bitcode stdlib**. Non inscriptible à l'aveugle : `size_of::<HirFunction>()` (480) peut bouger ou non et seul `ffi_symbols` le mesure. **À porter dans une vague avec build** ; le remède site par site est dans le hand-back `@arch` du 2026-09-30. |
| **FIND-11** | S3 | `hir_builder/expr/dispatch/calls/intrinsics/vector_builtins/helpers.rs`. | recoupe `@arch` |
| **FIND-12** | S4 | Correction documentaire mineure. | avec le lot qui la concerne |
| **COH5-4** | S3 | **Re-établi depuis le code : le fond est vrai, la mécanique était fausse, et le remède bute sur un contrat écrit.** Le fond : la paire `escape/mod.rs:96` (`stamp_escapes`) / `:111` (`promote_stack_allocations`) construit `OwnershipFacts` **deux fois au même pas**, et le second build est **redondant** — `stamp_escapes` n'écrit que `alloc.escape` / `closure.escape` (`escape/stamp.rs:58-59`), champ qu'`OwnershipFacts::build` **ne lit jamais** (aucun lecteur de `.escape` dans `axle_hir_facts`), donc les deux constructions rendent la même valeur. La mécanique, elle, est fausse : le ledger écrivait « séparés par le `ctor_inline` qui splice les corps » — or la table de pré-check (`transforms_schedule/pre_check.rs`, ordre pinné par `test_pre_check_schedule_order_is_pinned`) place `ctor_inline` en **ligne 6**, `escape_analyse` en **7** et `escape_promote` en **8** : les deux escape **suivent** `ctor_inline`, rien ne s'intercale entre elles. Deux autres corrections de comptage : `hir_checks/ownership/flow/mod.rs:96` est `#[cfg(test)]` (pas un site de production), et `hir_checks/ownership/mod.rs:24` construit **déjà** une fois par programme, son commentaire le disant. Les six autres sites de production sont à des **étapes différentes**, séparées par des rewrites de corps (`upsert_idiom`, `materialize_temps`, `drop_insertion`, `async_lowering`, post-check) — « une construction globale » y est donc **impossible par construction**, et seule la paire escape partage une étape. | **reste ouvert — le remède a un bloqueur nommé, et les deux formes coûtent.** Partager une construction entre deux lignes de table demande un canal d'état : les deux lignes escape sont des `xform_req` (`RewritePass`, `fn(&mut HirProgram)`) qui **ignorent** le `sink`. Les deux formes possibles sont (a) les basculer en `xform_input` et donner un `OwnershipFacts` au sink `XformInputs` — or le `//!` du sink dit « nothing here is ever written back », donc ce serait écrire contre son contrat ; (b) fusionner les deux lignes — ce qui perd deux labels pinnés, leur `requires` et le hook `on_ran` (`analyses_run.escape_analysis`). Le gain est **une marche de programme par compilation**, payée dans tous les profils (`EscapeAnalyse` et `EscapePromote` sont tous deux `PassTier::Lower`, donc actifs à `-O0` et sous LSP). À trancher dans une vague **avec build** : le choix entre (a) et (b) est un choix de contrat de schedule, pas un remède mécanique. Le `//!` de `retention.rs` qui justifiait le rebuild en citant cette paire est corrigé (il nommait `escape` « autour de » `ctor_inline` : faux). |
| **ARCH-2** | S4 | Le double-free d'un slot `owned_ffi_strings` est tenu par une **convention d'exécution** (remettre `null` après chaque `free`, pour qu'un second balayage lise `null`), documentée en un commentaire et épinglée par un seul test (`cleanup_chain.rs:272-289`). Aucun registre ne refuse un second `free`. Le pendant sema existe (`axle_sema_kernel::ownership::ReleaseLedger`) mais la garantie codegen est *runtime* : un registre Rust serait la mauvaise forme. | faible valeur, la convention **est** le primitif — reste ici pour ne pas être re-découvert |
| **ARCH-3** | — | **Écartés par `@arch`, verdict enregistré.** `tail_call_sites` (`program/mod.rs:285`) n'a aucun lecteur codegen : c'est une passe de relais intra-sema, la déplacer ne retire aucun fait (cosmétique). `HirRangeBinary.inclusive` relève de **HIR-07**. `ChunkSlots`/`refill_chunk_slots` (`alloc/arena_inline.rs`) : les écritures se font **dans la staticlib runtime**, codegen ne peut pas les intercepter — aucun type kernel ne ferme ce trou, on laisse. | — |
| **COH5-5** | — | **FLAT-1 requalifié par la mesure.** Les trois paires `x.rs` + `x/` (`bounds_dom`, `buf_count`, `len_source`) ne sont **pas** des familles éclatées : c'est l'idiome du module-racine Rust. Les huit fichiers plats privés d'`hir_analyses` sont des **mécanismes partagés** (`call_graph`, `div_facts`, `nonneg_facts`, `return_summary`, …), pas des passes. La seule famille réellement éclatée est la **non-négativité** : le vocabulaire est plat (`nonneg_facts.rs`, qui se déclare « the one non-negativity reader ») et ses déposeurs vivent dans cinq dossiers (`index_signedness/nonneg.rs:41`, `relational/nonneg.rs:70`, `range/eval.rs:36`, `positive_range.rs:60`, `malloc_check_downgrade.rs:38`). | requalifie le lot cible de FLAT-1 : la famille non-négativité, pas un rangement par nature |
| **COH6-1** | S3 | **Le plancher du registre de libération n'a aucun lecteur.** `ReleaseLedger::{unaccounted, unaccounted_acquired, unproven, withhold_unaccounted}` et leurs charges (`Resource`, `ResourceState`) sont `pub` dans `axle_sema_kernel/src/ownership/` et **zéro appelant** hors du noyau : `git grep -n "unaccounted\|ResourceState\|withhold_unaccounted\|unproven" -- crates/2-sema/axle_sema/src crates/2-sema/axle_hir_facts/src crates/3-codegen/axle_codegen/src` ne rend que des occurrences en prose. `drop_insertion` bâtit le registre et ne pose jamais la question du plancher — alors que la doc du noyau nomme `Unaccounted` « la direction qui fuit, et celle qu'aucun contrôle par producteur ne voit, parce que la panne est qu'aucun producteur n'a tourné ». | **Tranché : la porte reste, son consommateur est le diagnostic de fuite — pas `drop_insertion`.** La lecture du noyau ferme la première branche : `unaccounted` est **légitimement non vide sur du code correct**, et les deux tests de `resource.rs` le certifient — `test_rebind_leaves_the_abandoned_backing_unaccounted` (`:310`) exige que la storage qu'un `rebind` abandonne y figure, `test_a_claimed_abandoned_backing_leaves_the_unaccounted_set` (`:329`) montre qu'il faut la réclamer explicitement pour l'en sortir. Le `//!` de `unaccounted` le dit d'ailleurs : « abandoned storage is here too ». Un `assert!` en fin de marche dans `drop_insertion` rougirait donc le compilateur sur un programme valide — la valeur retournée, l'ancienne storage d'un store, et le paramètre `own` rendu par `returns_fresh`/`own_params` sont trois formes où personne ne fait de claim parce que la libération est *ailleurs*. Le plancher est un **rapporteur**, pas un invariant : il n'a de sens qu'entre les mains d'un consommateur qui écrit `E05xx` sur `unaccounted_acquired`, la famille que `bugs.md` §109 ouvre déjà. Les quatre méthodes restent `pub` — le jour où ce diagnostic existe, il les lit sans que le noyau bouge. |
| **COH7-1** | S3 | **`PassId` décrit vingt-et-un écrivains là où six faits portent une provenance — et son `//!` affirme le contraire.** `crates/0-base/axle_hir/src/stamp/pass.rs:12` écrit « One variant per *writer* … a pass that stamps nothing has no place here » ; compté variante par variante, **douze des vingt-et-un** n'ont **aucun** site `PassId::<V>` dans le dépôt : `BufCount`, `IndexSignedness`, `BoundsDom`, `BoundsRedundancy`, `LoopBoundsHoist`, `LoopShape`, `AllocRouting`, `ThreadLocality`, `ParamRcConvention`, `ParamRefAttrs`, `CtorInline`, `IntrinsicContract`. Leurs passes écrivent bel et bien — mais un **champ nu** (`static_buf_count`, `idx_signedness`, `BoundsCheckPolicy::Elided`, `HirAllocStrategy`, `RefcountAtomicity`, `CtorDisposition`), pas un `Stamped`. Le HIR ne porte d'ailleurs que **cinq** champs `Stamped<…>` (`git grep "Stamped<" crates/0-base/axle_hir/src`) : `narrowing_fit`, `returns_fresh_alloc`, `guard`, `lhs_range`, `rhs_range`. | **vague avec build** — même bloqueur que HIR-10 : `PassId` est **sur le fil**. `HirCastExpr::narrowing_fit: Stamped<NarrowingFit>` (`expr/payloads.rs:610-611`) est `#[serde(default)]`, **pas** `skip`, et le HIR est sérialisé dans `HirFunctionExport::generic_body` : bincode indexe les variantes **positionnellement**, donc retirer une variante du milieu décale la suite et exige un bump de `CURRENT_SCHEMA_VERSION` + un ré-embed du bitcode stdlib. **Tranché : la seconde branche, exécutée.** Le compte est revérifié variante par variante — douze à zéro site (`BufCount`, `IndexSignedness`, `BoundsDom`, `BoundsRedundancy`, `LoopBoundsHoist`, `LoopShape`, `AllocRouting`, `ThreadLocality`, `ParamRcConvention`, `ParamRefAttrs`, `CtorInline`, `IntrinsicContract`), neuf avec au moins un. La réduction demanderait le build (bincode positionnel : retirer une variante du milieu décale `narrowing_fit`), donc le `//!` de `stamp/pass.rs` cesse d'affirmer « one variant per writer » : il dit que la variante est le vocabulaire de provenance, qu'une passe à champ nu est nommée sans site tant que ce champ n'est pas promu en `Stamped`, et que la variante rejoint le fil à ce moment-là. Le titre passe de « The pass that stamped a fact » à « The pass that concluded a fact ». Reste ouvert : la réduction elle-même, dans la vague qui porte déjà HIR-10. |
| **COH7-2** | S3 | **`Reason` : dix des trente-quatre variantes ne sont produites par aucun site** — `SymbolicLengthGuard`, `CallerEntryFact`, `ClassInvariant`, `IntrinsicUnchecked`, `ReceiverTypeStaticArray`, `ReceiverTypeDynamicArray`, `ReboundBufferHeader`, `ElementNeedsTeardown`, `NoWriteThroughAndNoEscape`, `WriteOnlyNoRead`. Les deux mécanismes qui les produiraient, `Stamped::new` et `decision::Outcome::Applied(Reason)`, ne les nomment jamais. **Sous-constat, et c'est une distinction perdue, pas du texte mort** : les deux seuls sites de journalisation du moteur relationnel, `hir_analyses/bounds/relational/trace.rs:83` et `:168`, écrivent tous deux `Outcome::Applied(Reason::RelationalUpperAndLower)` **quelle que soit la prémisse** — une élision reposant sur un invariant de classe (`class_invariants`, publié par `relational/class_invariant.rs:36`, consommé pour l'élision SwissTable `keys[h & self.mask]`) et une élision reposant sur une relation différentielle ordinaire se lisent à l'identique dans le journal. `ReboundBufferHeader` a le même pendant nu dans `PassId::BufCount` (COH7-1) : la réparation de `static_buf_count` (`buf_count.rs:13`) ne consigne rien. | même bloqueur que COH7-1 (index serde sur le fil), donc même vague. Le `//!` de `reason.rs` (« A family gains variants as its analysis gains rules ») plaide pour produire la raison là où la prémisse est connue ; il ne couvre pas les cinq variantes dont l'analyse existe et ne les produit pas. **Préalable nommé à la lecture** : les deux sites de journalisation (`relational/trace.rs:78,168`) écrivent `Applied(Reason::RelationalUpperAndLower)` sur `v.proven()`, et `Verdict` (`axle_sema_kernel/src/bounds.rs:179`) ne porte que `upper` et `lower` — la **source** de la preuve (intervalle, différentiel ordinaire, invariant de classe publié par `class_invariant.rs:36`) n'est nulle part dans le verdict ni dans `Stores`. Produire `ClassInvariant` là où la prémisse est connue exige donc que le noyau fasse remonter cette source jusqu'au verdict : un changement de plomberie de `bounds::verdict`, pas un `match` corrigé au site. C'est le seul chemin, et il est à porter avec la réduction de COH7-1. |
| **K2-1** | S3 | **Deux marches du même `extends` dans un seul fichier.** `hir_builder/type_def/trait_default.rs:110` (`metadata_default_method_names`) et `:294` (`find_metadata_default_export`) réimplémentent la même fermeture transitive — mêmes graines `c.traits`, même `visited`, même `stack.pop()` LIFO, même `export.extends` empilé — pour deux lecteurs (les noms à graffer / le corps d'un nom). Le noyau porte l'ordre : `dataflow::walk_ordered(_, Order::Depth, _)` (`ordered.rs:74`), dont le module nomme déjà ce cas d'usage (« a pass that runs before ids exist walks the same way over names »). | **reporté — le contrat d'ordre est fragile et pinné.** `walk_ordered` **inverse ses graines** pour que la *première* nommée gagne, la copie fait gagner la **dernière** (`Combo : A, B` → le corps de B, pinné par `test_trait_default_diamond_body_comes_from_the_last_named_trait`, `trait_default.rs:593-623`) : les graines doivent être passées **inversées**, et une inversion oubliée change silencieusement quel corps par défaut est greffé — un rouge de test, pas un build cassé, donc invisible à `cargo check`. Le second lecteur n'a pas la carte `ast_traits` sous la main (`fill_metadata_default` reçoit `ctx`/`c`/`method_name`), donc partager la marche demande de la lui faire porter. À faire dans une vague avec le **build**, pas à l'aveugle. |
| **K2-2** | S3 | **Une marche post-ordre sans foyer noyau.** `hir_codegen/types/decl_types.rs:140-196` (`body_order`/`visit_body`) est le **seul** parcours du back end sans primitive noyau : DFS post-ordre sur les arêtes d'enfant inline *et* de payload d'énum, un ensemble `done` + `visiting` à la main. `dataflow::walk_ordered` ne convient pas — il est pré-ordre et **l'ordre y est la réponse**. Ce qui manque est `graph::post_order(nodes, successors) -> Vec<N>` avec une garde de cycle explicite, rapportant un graphe non ordonnable au lieu de tourner. L'enjeu est nommé par le code : un struct opaque « measures zero », donc une arête manquée est une **mauvaise disposition**, pas une erreur de compilation — « the program links and reads garbage ». | **reporté — précédé par un ajout de primitive noyau.** Écrire `graph::post_order` (module + `//!` + garde de cycle + tests) est un lot à part, puis migrer `decl_types.rs`. Ordonné après la primitive, jamais l'inverse. |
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
`verdict/`, `tables/` — cohérents ou déjà subdivisés · `axle_codegen/src/labels.rs`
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
| **ALLOWLIST** | `crates/7-dev/axle_internal_lint/src/passes/file_length.rs:115` | `schedule.rs` est allowlisté à `Oversized`. La règle **reporte une entrée qui ne silence rien** (`:170`) — si une réduction future passe le fichier sous 450, il faut **retirer** l'entrée. **Vérifié le 2026-09-30 : les seize entrées silencent encore quelque chose.** La plus serrée est `async_lowering/segments.rs` à **464** lignes de production pour un cap à 450 — les quinze autres vont de 494 à 1050. Un lot qui touche un fichier de cette liste relit son entrée. |
| **REF-PATHS** | `file_length.rs` (allowlist) ; `axle_doccheck/src/universe.rs:220,286,304` | Un déménagement **casse ces chemins codés en dur**, et une entrée d'allowlist qui ne silence plus rien est **reportée** : tout lot FLAT traite `file_length.rs` dans le même commit. Vérifié à la source : les trois chemins d'`universe.rs` — `hir_builder/expr/leaves/scoped_path.rs`, `hir_passes/pipeline.rs`, `axle_hir/src/{expr,stmt}/mod.rs` — ne sont sous **aucun** lot FLAT prévu ; le drapeau ne mord que si un lot futur les déplace. |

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
- **2026-10-01** — **HIR-09 rendu : le fait n'a plus qu'un porteur, et le garde
  qu'il justifiait meurt avec lui.** Le constat était juste, vérifié site par
  site avant d'écrire : `ctor_inline` pose `alloc.ctor = InlinedAtSite` et
  `sites.insert(init_id)` au même pas, sur le même nœud, et le codegen ne lit
  **que** le champ (`alloc/site.rs:31`) — la table n'avait aucun lecteur dans le
  back end, contrairement à ce que disaient deux commentaires (`program/mod.rs`
  : « codegen's `lower_alloc` skips `invoke_ctor` for them ») et le doc de
  `try_splice` (« codegen skips the ctor call for any alloc whose id is in the
  set »). La table, sa ligne de `fingerprint`, son exemple dans `id_refresh` et
  le plombier de `ProgramTables` partent ; les deux lecteurs sema lisent le
  nœud — `Scan` avait déjà la `HirAllocation` en main sous son test d'appartenance,
  et `inlined_container_locals` échange un `contains(&init.id)` contre un
  `matches!` sur les quatre variantes d'allocation.
  **Le garde `HirNodeId(0)` tombe aussi, et c'est le point à retenir** : il
  refusait l'inline d'un site à id partagé parce qu'une clé zéro aurait atteint
  *toutes* les allocations zéro. La clé disparaissant, la raison disparaît — la
  doctrine §7 (« une justification qui nomme un mécanisme meurt avec elle ») et
  « Leave no shadow » commandaient de le retirer plutôt que de le garder sans
  motif. Le test qui le pinnait (`B8 regression`) est réécrit sur la vérité
  courante : un site à id nul s'inline comme un autre. Le second test qui
  n'existait que pour vérifier l'accord entre les deux porteurs devient
  `test_run_stamps_only_the_spliced_container`, qui garde la seule chose qui
  compte encore — un seul nœud estampé, et c'est le conteneur, pas ses enfants.
  Deux docs suivent : `allocator-routing.md` (le saut de `invoke_ctor` se dit par
  la disposition, pas par la table) et le doc de `verdict::ctor`.
- **2026-09-30** — **La dette de « perte de source » est soldée : quatre
  one-liners, quatre verdicts, zéro ligne de `crates/`.** Les constats `F3`…`V4`
  venaient d'agents `coherence` en lecture seule, donc n'existaient que dans un
  hand-back. Trois ont été re-établis depuis le code et **aucun n'était un
  doublon** : `F3` dissous (le `//!` de `cfg/descent.rs` nomme déjà ses deux
  pilotes *et* ce qui bloque chacun), `F4` réfuté (deux évaluateurs, mais deux
  questions : `Some(200)` non vérifié pour E0001 contre `Some(-56)` du registre),
  `F6` réfuté (`IntRange` semi-ouvert est la langue du juge `window_standing` et
  du diagnostic E0293 ; nu, `Interval::top()` rendrait `PastBound` sur un accès
  valide), `V4` écarté (`AttrKind` est 17 variantes unit ; la position est la
  porte d'apply, et le seul indice nu est validé contre l'arité).
  Le motif commun est instructif : un constat de lecture seule se trompe **sur ce
  qu'il n'a pas exécuté** — `F4` sur la valeur rendue, `F6` sur l'entrée ⊥,
  `V4` sur ce que le type porte réellement. La règle « re-établir d'abord »
  n'est donc pas une formalité : elle a changé le verdict **quatre fois sur
  quatre**. Deux désaccords doc/code ont été repérés en chemin et laissés
  (`bounds-analysis.md:3` dit fermé quand le type est semi-ouvert ;
  `from_interval`'s doc annonce deux dégradations, le code n'en implémente
  qu'une) — annotés sous F6, non corrigés.
- **2026-09-29** — **`cargo build` ne compilait pas les tests, et le rouge a tenu
  huit jours.** `cargo build -p axle_sema` ne compile pas les modules
  `#[cfg(test)]` : sa réussite ne dit rien d'eux. La variante `--tests` a montré
  quatre sites cassés. Deux sont nés des découpages ci-dessus (un test inline
  perd les noms que la fontaine `use super::*` lui fournissait tant que le
  fichier d'entrée les importait) ; **deux étaient antérieurs et poussés**
  (`cd60e8f99`, 2026-09-21) — `len_source/tests.rs` construisait un
  `HashSet<LocalId>` depuis un `&[u32]` sans convertir. Le régime du chantier
  (« un `cargo build` en fin de vague ») était donc aveugle par construction :
  la commande utile est `cargo build -p <crate> --tests`, qui compile les deux.
- **2026-09-29** — **FIND-09 rendu, les quatre `mod.rs` scindés.** Le constat était
  une mesure, pas un jugement : quatre `mod.rs` à 4-5 lignes du cap, donc quatre
  points d'entrée de passe portant un mécanisme qui n'était pas la passe. Chacun
  est scindé sur sa couture — `self_tail_call` (`eligibility` / `journal` /
  `transform` / `rewrite`), `termination` (`walker`), `range` (`ctx` /
  `collect`), `loop_arena_scope` (`annotate` / `origin`) — et chaque `mod.rs` ne
  garde que son `//!`, sa racine et ses ré-exports. Aucun lecteur hors du dossier
  n'est édité : ce que la racine exposait, elle le ré-exporte.
  Le piège, rencontré deux fois, **vaut d'être écrit** parce qu'il est invisible :
  en Rust un item privé n'est visible que dans le module qui le **définit** et ses
  descendants. Déplacer un struct de `x/mod.rs` vers `x/ctx.rs` **rétrécit** ses
  membres privés à `x::ctx` — les frères (`x::eval`, `x::env`) sont des enfants
  de `x`, pas de `x::ctx`, et perdent l'accès (E0624/E0616). Le remède qui
  restaure exactement la portée d'avant est `pub(super)` dans `x::ctx` :
  visible dans `x` **et ses descendants**. Symétriquement, un `pub(super) use`
  ne peut pas ré-exporter un item lui-même `pub(super)` du même parent — le
  ré-export serait plus large que la chose (E0364) — et le `use` privé suffit,
  puisque l'enfant l'atteint par `super::`.
- **2026-09-29** — **SAMPLE-ORPHELIN retiré, le drapeau était un fait accompli.**
  Vérifié à la source avant de retirer la ligne : `EXPECTED_EXIT: 0`, corps
  intact, et la prose nomme `positive_range` / `nonneg_facts` — plus la variante
  unsound (`is_positive()`) qu'elle documentait. Rien à faire : une entrée
  laissée en place pour un travail déjà fait coûte au lecteur suivant le fichier
  entier.
- **2026-09-29** — **COH5-3 rendu, l'entrée retirée.** Le constat était juste :
  aucun code hors d'`axle_sema` ne nomme un module d'`hir_analyses` — les hits
  d'`axle_hir` et d'`axle_codegen` sont des commentaires qui nomment l'auteur
  d'un stamp, et les seuls appelants réels sont la table de `schedule`. Les
  cinquante-quatre `pub mod` deviennent `pub(crate)`, le ré-export de racine
  suivant ; `pub(crate) mod hir_analyses` dans `lib.rs` ferme la porte pour de
  bon. La preuve est le compilateur : aucun lecteur extérieur ne survit à la
  fermeture.
- **2026-09-29** — **READ-8 ↳ trous fermé par le fond, pas par une note.** Le
  trou était un faux négatif mesuré : `hir-read-outside-reading-surface`
  n'ancrait que sur les trois accesseurs (`current_local` / `current_param` /
  `current_fn`), donc un `&HirFunction` **reçu en paramètre** échappait à la
  règle — un lowerer qui prend `f: &HirFunction` lisait chaque stamp sans rien
  de rouge. La règle ancre désormais aussi sur le **type** : un paramètre typé
  `&HirLocal` / `&HirParameter` / `&HirFunction` est un handle pour tout le
  corps. Élargir l'ancre a fait apparaître **36 sites réels** dans
  `axle_codegen` (le 38 initial moins deux lignes de `units.rs`) ; le lot est le
  routage des 29 restants par des lecteurs nommés — `read/function.rs` gagne
  `kind`, `body`, `tail_expr_returns`, `is_native`, `c_export`,
  `inline_hint`, `closure_env`, `return_nullability`, `returns_fresh_alloc`,
  `body_may_throw`, et `read/parameter.rs` naît (`abi_attrs`, `ty`).
  Deux bornes sont **décidées et écrites**, pas subies. (1) Le champ `id` sort
  du sujet : il **adresse** le nœud, il ne dit rien de lui, et c'est ce que les
  lecteurs de la surface prennent en argument — le flaguer demanderait une
  cérémonie pour atteindre la porte que la règle désigne. (2)
  `axle_codegen/src/units.rs` est une **porte** : `read/` est
  `pub(in crate::hir_codegen)`, donc le lecteur que la règle prescrit n'y est
  pas appelable par construction — le partitionneur d'unités répond « ce corps
  est-il émis, est-il répliqué » *avant* qu'une unité de codegen existe.
  Le premier jet est passé **rouge** au `cargo check` (module `function`
  privé depuis `units.rs`, `ClosureEnvLayout` non-`Copy` → `Option<&_>`), ce
  qui est exactement l'information cherchée. `axle_internal_lint` et
  `axle_doccheck` verts ; deux tests neufs dans `tests/passes.rs` (le paramètre
  refusé, `id` accepté) ; `pipeline.md` et `codegen/README.md` rendus vrais.
- **2026-09-29** — **CONV-004, le miroir `EmitState` d'un fait `HirFunction`
  démonté.** Cinq champs (`current_class`, `current_fp_mode`,
  `current_fn_uses_arena`, `current_fn_uses_arena_finalizers`,
  `current_fn_is_program_entry`) étaient le `HirFunction` recopié au seuil
  d'`emit_body` — deux écrivains d'un fait, et `current_class` jamais lu par
  personne. L'ancre `current_fn_id` était déjà là, et `ctx/resolve.rs` portait
  déjà le contrat que les cinq contournaient. Effet net : **−7 lignes de
  production**, cinq sites de semis supprimés, aucun changement d'IR. Le
  premier jet lisait `.uses_arena` directement sur le nœud rendu par
  `current_fn()` : `axle_internal_lint` l'a refusé (`hir-read-outside-reading-surface`),
  ce qui est exactement le comportement voulu — d'où deux lecteurs nommés dans
  `read/function.rs`, et `current_fp_mode` dans `ctx/resolve.rs`, porte déclarée
  de la table de confinement. Docs emportées dans le même commit
  (`codegen/pipeline/state-carriers.md`, `memory/tiers/arena.md`).
- **2026-09-29** — **Deux rouges réels trouvés en passant, tous deux du fait de la
  campagne, tous deux réparés.** (1) `confine.rs` à **597 lignes de production**
  sans entrée `ORGANIC` : `--rule file-too-long` le reportait et
  `test_the_repository_itself_honours_every_rule` (qui assère
  `outcome.report.is_empty()` sur tout le dépôt) était **rouge** — FIND-05 avait
  ajouté le walker `HirNodeFieldRead` sans que le lint soit relancé. Scindé sur
  la couture, trois responsabilités nommées : `confine/{mod,table,walk}.rs`
  (79/211/330). (2) `axle_doccheck` sortait en **1** sur treize citations mortes,
  toutes laissées par des lots de la campagne (FLAT-4 `program::` →
  `{model,query,mint}/`, READ-8 `effective_return_type` →
  `signature_return_type`, FIND-06 `HirExprKind::write` — une *méthode*, hors du
  namespace fermé qu'un gate ne peut donc jamais confirmer, un déménagement
  `shared_array::` → `shared_call::`) plus deux ancres et une section mortes
  d'avant la campagne. Les deux gates sortent à 0 sur tout le dépôt.
- **2026-09-29** — **Redite de commentaires, axe 1 : la famille
  `BuilderError` drainée.** Une même phrase (« otherwise propagates an inkwell
  `BuilderError` ») répétée sur **trente-et-une portes** — vingt dans
  `axle_codegen_kernel/src/builder/`, onze à la racine du kernel et dans
  `axle_codegen`. Chaque bloc est supprimé *entier* quand il n'est que la
  redite ; ne survit que la clause propre à la porte (`aggregate.rs` « if LLVM
  answers at another aggregate kind », `memory.rs::field` « la *requête* est
  fausse plutôt que le module émis, ce qui pointe le lecteur vers l'appelant »).
  Le fait vit une fois : le doc de `FnBuilder` (`builder/mod.rs`), le `//!` de
  `builder/error.rs`, le doc de `CodegenError`. Deux commits, `−107` net.
- **2026-09-29** — **FIND-10 rendu.** `hir_builder/stmt/misc.rs` était le seul
  fichier du dossier à ne pas porter le nom de la construction qu'il abaisse :
  trois enveloppes d'une dizaine de lignes et `super(...)`, qui à lui seul pèse
  183 lignes et **décide** (il résout le ctor de base et l'estampe). Le `//!`
  mentait d'ailleurs sur son quatrième membre — « each one is a thin structural
  wrapper » est vrai des trois premiers, faux du dernier. → `synchronized.rs`,
  `defer.rs`, `free.rs`, `super_call.rs`, le nom des trois frères déjà présents
  (`release_slot`, `return_stmt`, `if_stmt`). **`super_ctor.rs` — le nom que la
  ligne proposait — a été écarté pour `super_call.rs`** : la construction du
  langage est `super(...)`, `ctor` est le mot d'à-côté, et c'est déjà le nom de
  son lecteur codegen (`hir_codegen/expr/super_call.rs`) — CONV-039. Sept
  citations repointées (quatre `//` de sema, deux de codegen, une page
  d'erreurs), les quatre appels de `stmt/mod.rs`, et le bloc `stmt/` de
  `sema/tree.md` remis sur les comptes réels.
- **2026-09-29** — Lot 1 vérifié et clos sur disque : les trois passes écrivaient
  déjà le fait sur le nœud, les registres programme étaient de purs doublons, les
  tests fidèlement repointés, les trois `verdict/` vidés supprimés.
- **2026-09-29** — `schedule.rs` compressé (consigne commentaires). Diff vérifié
  commentaires-seulement ; l'entrée d'allowlist reste valide (589 > 450).
- **2026-09-29** — Prompt d'origine gravé verbatim (§0), pour survivre à la
  compaction.
- **2026-09-29** — **COH5-1 retiré** : `range/env.rs` lit `Interval::proves_nonneg`
  (le lecteur du kernel qui refuse ⊥) et non plus `is_nonneg`, et le test qui amène
  `new = ⊥` — celui que l'entrée réclamait d'écrire d'abord — existe
  (`test_widen_interval_bottom_input_keeps_the_widened_range`). La ligne du ledger
  décrivait un état qui n'est plus.
- **2026-09-29** — **FIND-01** rendu. Vérifié indépendamment : le codegen est bien
  iso-comportement, et le second foyer qu'il signale est réel — classé **FIND-13**
  et attribué ; il diverge dans le sens non sûr.
- **2026-09-29** — **FIND-06** rendu : un fait, une implémentation, six lecteurs
  migrés. Le dev n'ayant pas `Bash`, le fichier vidé restait sur disque — supprimé
  par la session (`git rm -f`).
- **2026-09-29** — **`@arch`** (2ᵉ passe, kernel-safety + trous HIR) rendu :
  inventorié les invariants tenus par convention dans sema/codegen et les faits
  portés deux fois. Catalogué en **ARCH-1** (`ScopeStacks::assert_clean` est une
  liste, pas un mécanisme), **ARCH-2** (double-free `owned_ffi_strings` tenu par
  convention d'exécution), **ARCH-3** (écartés motivés), **HIR-09**
  (`inlined_ctor_sites`, le meilleur rapport) et **HIR-03** (découpage en deux
  lots + la question à trancher). Choix : **HIR-09 d'abord**.
- **2026-09-29** — **`@arch`** rendu : sept constats de dossier plat (FLAT-1…7) et
  un de table noyée (TBL-1), plus trois écartés motivés. FLAT-5 choisi en premier
  (meilleur rapport, cloisonné, aucune allowlist touchée) ; FLAT-1 et FLAT-4 sont
  **sérialisés derrière** le dev FIND-04/05, qui tient `file_length.rs`.
- **2026-09-29** — **V2** rendu : les dix fabriques de `labels.rs` délèguent à
  `axle_codegen_kernel::module::vector_intrinsic_symbol`, **égalité de chaîne
  prouvée site par site**. `builtins/bits.rs` asserte désormais la **propriété**
  (`int_intrinsic_symbol(stem, bits)`) au lieu de l'**orthographe** (`.i{bits}`) —
  c'est la doctrine « dériver le fait de la propriété, jamais de l'écriture ».
- **2026-09-29** — **FIND-13** rendu : le second foyer de l'ABI lit la porte
  unique. Le dev a signalé spontanément la **seconde conséquence** (un grant
  d'attributs, pas un retrait) et l'a argumentée — c'est consigné ci-dessus, et
  c'est le genre de débordement qu'un lot proportionné peut assumer quand il est
  démontré sound.
- **2026-09-29** — FIND-04/05 rendu ⇒ `file_length.rs` libre ⇒ **FLAT-4+TBL-1**
  lancé. F3/F4/F6/V4 restent tenus : quatre agents écrivent déjà en parallèle,
  et la contrainte machine (pression mémoire) borne la vague.
- **2026-09-29** — **V1/V3/V5** rendu. V1 est le motif visé par la doctrine du
  kernel : `Callee::Fat { code, env }` rend l'état incohérent **inexprimable**
  (plus d'`Option` que l'appelant doit remplir juste) — une garantie par le
  **type**, pas par la discipline des appelants. V3 remonte un `panic!`-family
  en refus dans `validate()`. V5 est de la graphie.
- **2026-09-29** — **F4 rendu : le constat est faux.** Écrire le lot pour « établir ou
  réfuter d'abord » a payé — le dev a produit un **contre-exemple** (`100 + 100 : i8`
  → 200 par l'un, −56 par l'autre) au lieu de chercher un survivant à élire. Deux
  évaluateurs, deux questions, deux conservatismes opposés sur ⊥. Zéro fichier
  touché : c'est un lot qui vaut par ce qu'il **n'a pas** fait.
- **2026-09-29** — **Perte de source constatée** : les trois audits de cohérence
  étaient en lecture seule et leurs constats `F3`…`V4` n'existent que dans des
  hand-backs. Consigné comme un principe opératoire au §2 plutôt que découvert
  au moment d'écrire un lot.
- **2026-09-29** — Drapeau **SAMPLE-ORPHELIN** refermé par la session, seule :
  commentaires-seulement, le contrat du sample intact. Le drapeau **REF-PATHS**
  a été vérifié à la source et sa portée resserrée (les trois chemins codés en
  dur d'`axle_doccheck` ne sont sous aucun lot prévu).
- **2026-09-29** — **COH5-2 tranché : supprimé.** Le constat était à moitié faux et
  à moitié juste, et c'est la moitié juste qui a décidé. **Faux** : le créneau du
  kernel n'est pas `()` — `analyses_table` instancie `Inv = FactSet`, le crochet
  `Box::new(facts::apply)` **est** branché, et les trois lignes `rewrite!`
  déclarent chacune `destroys = FactSet::NONE` avec leur raison écrite. La porte
  d'invalidation *du kernel* est vivante. **Juste** : `axle_hir` en portait une
  **seconde**, `stamp/invalidation.rs`, et celle-là est un **îlot
  auto-référentiel** — `invalidate`, `Invalidates`, `destroys`,
  `clear_node_keyed_tables`, `Reason::invalidation_group`,
  `PassId::survives_renumbering` et `Stamped::invalidated_by` n'ont **aucun
  appelant hors de leurs propres tests**, dans tout le dépôt. Supprimé : la
  doctrine §7 (« une justification qui nomme un mécanisme meurt avec lui ») et
  « Leave no shadow » s'appliquent — et le module **mentait**, en annonçant une
  défense déclarative que rien n'appelait. Les deux moitiés vivantes du même
  souci restent seules : `axle_sema/src/pass/facts.rs` (les bits d'analyse) et
  `axle_hir/src/build/id_refresh.rs` (`NodeIdRemap`, le renumérotage par clone).
  `PassId` et `Reason` **restent** : ils sont la provenance que lisent
  `div_facts.rs:126`, `gep.rs:232` et `axle_mcp`.
- **2026-09-29** — Drapeau **TBA-PARAM-ABI** refermé par la preuve rouge : une
  variante sonde ajoutée à `HirTypeDef` fait tomber `cargo build -p axle_hir` en
  **`E0004` sur 15 sites** — le cycle de compilation est donc complet et
  l'énumération n'est pas `#[non_exhaustive]`. La sonde a été retirée, l'arbre est
  propre. C'est la même porte unique que **FIND-13** fait lire à
  `param_abi_attrs` : les deux constats se referment sur le même mécanisme.
- **2026-09-29** — **FIND-02 rendu** : les dix `unsupported` de codegen sont
  classés. Le critère n'est pas inventé, c'est celui du ratchet lui-même — « une
  étape transitoire, et le compte est la dette » : sema refuse en amont avec un
  `E0xxx` pointé, ou le verdict descend sur le nœud. Trois formes coexistent, et
  **une seule est juste** :
  1. **Le verdict est porté par le nœud HIR** — `HirPattern::Unsupported(what)`
     (`match_expr/pattern_lower.rs:91,96`), transcrit par
     `expr/match_pattern.rs:99`. Sema décide et estampille, codegen lit : le
     contrat fondateur à l'état pur, et le seul site qui n'a rien à changer. La
     distinction vit **dans le tag**, pas dans l'arm — trois des douze
     (`NULL_ON_NON_NULLABLE`, `STRING_ON_NON_STRING`, `RANGE_ON_NON_INTEGER`)
     accompagnent un E0001 émis juste avant, les autres (`FLOAT_LITERAL`,
     `VARIANT`, `OR_BINDING`) sont des formes réellement non lowerées. C'est la
     forme vers laquelle les autres sites convergent.
  2. **Sema refuse déjà, l'arm est un filet mal nommé** — `super_call.rs:32`
     (E0001 `super_call_outside_method`), `loops/mod.rs:335` (E0517/E0518),
     `spawn.rs:178` (E0712, et une classe non-handle a toujours un ctor
     synthétisé). Nommés `unsupported`, ils devraient l'être
     `internal_err(*_LEAKED_PAST_SEMA)` comme leur voisin immédiat
     `spawn.rs:175`. → **FIND-15**.
  3. **Sema ne refuse rien** — `transitions.rs:69` / `:120` (`Shared<i32>` résout
     en `HeapShared(I32)` : le seul contrôle sema porte sur la classe-handle,
     E0031) et `super_call.rs:36` / `:39` (`resolve_super_target` rend `None`
     sans diagnostic). Le refus tombe donc à codegen, **sans span** — et les deux
     premiers par un littéral inline, seconde violation (CONV-008). → **FIND-14**.
  Reste `expr/calls.rs:94` (`HirCallTarget::Import`) : la forme n'a **aucun
  producteur** dans le pipeline — `unsupported_features.rs:98-102` l'énonce, et
  l'import non résolu est E0002 au site d'appel — l'arm n'existe que parce que le
  dispatcher est exhaustif. Ni refus ni trou : un filet d'exhaustivité, à laisser
  tel quel et à compter pour tel. Le `BASELINE = 10` du ratchet ne descend donc que
  quand 2 et 3 sont traités ; le classement, lui, est fait.
- **2026-09-29** — **FIND-15 rendu** : les trois arms de la forme 2 sont devenus
  ce qu'ils sont — des gardes de dérive, pas des refus. `super_call.rs:30`
  (`SUPER_OUTSIDE_CLASS_LEAKED_PAST_SEMA`), `loops/mod.rs` (`FOR_OVER_NON_RANGE_LEAKED_PAST_SEMA`),
  `spawn.rs:178` (`SPAWN_CLASS_NO_CTOR_LEAKED_PAST_SEMA`), chacun par `internal_err`,
  dans la convention de la famille `gate_violations`. Le `BASELINE` du ratchet suit :
  **10 → 7**. Le test `stmt/tests.rs::test_for_of_non_range_reports_internal_err` est
  la preuve du troisième : il assère `CodegenError::Internal`, donc il rougit si l'arm
  redevient un refus utilisateur. Ce qui reste sous `unsupported` est exactement
  **FIND-14** — cinq sites, chacun nommant désormais un vrai trou de sema.
- **2026-09-29** — **FIND-14 rendu** : la forme 3 (sema ne refuse rien) a été
  fermée **par le haut**, ce que la ligne du ledger demandait — trois `E0xxx`
  neufs, chacun au span de l'appel : **E0039** (`Shared::wrap` / `try_unwrap`
  sur une charge utile sans classe dessous, dans `shared_transition_call`),
  **E0040** (`super(...)` dans une classe sans base) et **E0041** (`super(...)`
  sans ctor sur la chaîne, `stmt::misc::super_call`). `resolve_super_target` a
  pour cela cessé de rendre `Option` : `SuperTarget` nomme le **chaînon
  manquant**, donc le match est exhaustif et l'arm `NotInAClass` reste le seul
  `None` (E0001 déjà émis). Les quatre arms codegen suivent — `internal_err`
  sur deux constantes neuves de `gate_violations` ; `SUPER_OUTSIDE_CLASS_LEAKED_PAST_SEMA`,
  `SUPER_BASE_MISSING` et la fabrique `super_base_no_ctor` (dont le message
  fuyait un `TypeId` interne) disparaissent, sans appelant restant. Preuve : les
  trois `compile_fail` neufs (`shared_wrap_non_class`, `super_in_class_without_base`,
  `super_base_declares_no_constructor`), et le `BASELINE` du ratchet qui suit —
  **7 → 3**. Ce qui reste sous `unsupported` est la forme 1 (`match_pattern.rs`,
  le verdict porté par le nœud) et le filet d'exhaustivité de `calls.rs`.
  **Vu rouge, pas déduit** : les trois samples passés au `axle check` du CLI
  fraîchement bâti rendent exactement `E0039` sur `Shared::wrap(x)` (`i32`),
  `E0040` sur `super()` dans une classe sans base, `E0041` sur `super()` sous
  une base sans ctor — chacun au span du site, là où la version d'avant
  n'affichait rien.
- **2026-09-29** — **ARCH-1 rendu, et par un mécanisme plus fort que celui que la
  ligne proposait.** Le constat était **vrai** : `assert_clean` énumérait ses
  quatre piles à la main, et le commentaire exemptait les deux autres en prose.
  Le correctif (`a382a31b1`) fait mieux que la politique de frontière
  (`Empty` \| `Retained`) demandée : la méthode **déstructure `Self` sans `..`**,
  donc une pile ajoutée à `ScopeStacks` **ne compile pas** tant qu'elle n'a pas
  son verdict, et la lier à `_` *est* ce verdict. Un fait tenu par le compilateur
  bat un fait tenu par un test — c'est précisément le reproche que la ligne
  adressait à `ScopedCacheSet`, dont la liste `scoped()` est, elle, écrite à la
  main et seulement *testable* (`live_entries` compte ce qui reste après une
  invalidation) : l'exemplaire cité est plus faible que le remède adopté. Ligne
  supprimée.
- **2026-09-29** — **FLAT-6 rendu.** La racine de `hir_codegen/` était le seul
  endroit du dossier organisé par le type Rust et non par la taxonomie du
  langage : onze fichiers plats, trois natures. → `types/` (le fait HIR → LLVM :
  la table, l'étiquette RTTI, les définitions de struct, la représentation du
  nullable), `state/` (où vit la valeur d'une liaison, ce que le module
  partage), `exit/` (la chaîne de sortie propre, les sondes de terminaison).
  **`flow/` — le nom que la ligne proposait — a été écarté pour `exit/`** :
  « flux » est le mot de qui lit le compilateur de l'extérieur, « sortie de
  corps » celui du langage qu'on compile (CONV-039), et la famille ne contient
  que ça. Le déménagement ne coûte aucun lecteur : `hir_codegen/mod.rs`
  ré-exporte les trois familles sous leurs anciens noms, donc
  `crate::hir_codegen::slot` & co. résolvent inchangés. Un seul ré-export a dû
  changer de portée — `ExitReason`, qu'un `pub(crate) use` ne pouvait pas
  ré-exporter depuis un `pub(in crate::hir_codegen)`. Deux liens intra-doc qui
  nommaient une cible qu'aucun chemin n'a jamais portée sont repointés sur
  l'item : `crate::hir_codegen::misc` (aucun module de ce nom) → `runtime`, et
  `emit_function_exit` — une méthode de `ProgramCodegen` depuis toujours — hors
  du chemin de module où il était écrit. Cinq citations corrigées dans
  `codegen/` (dont trois fichiers `.rs` de la racine) et le paragraphe de
  taxonomie du `README` de la crate.
- **2026-09-30** — **Une seconde porte existait, huit sites la contournaient.**
  `HirProgram::iter_user_functions()` / `_mut` sont documentés comme *la* façon
  de sauter les natives, et quarante-cinq sites les utilisent ; huit recodaient
  encore `for f in &program.functions { if f.is_native { continue } }`. Le corps
  de chacune de ces huit boucles ne touche rien d'autre que `f`, donc l'emprunt
  est équivalent : `iter_user_functions_mut` prête `program` entier là où
  `.functions.iter_mut()` ne prêtait qu'un champ. Quatre sites restent sur la
  main, chacun pour une raison nommée et non par oubli : `arena_usage` et
  `upsert_idiom/slot_preserving` **font** quelque chose des natives (poser le
  drapeau à faux / les semer dans la taint) au lieu de les sauter ;
  `param_abi_attrs` saute les natives qui ne *parlent* pas pour leur symbole,
  c'est-à-dire un prédicat qui n'est pas `is_native` ; `drop_insertion/driver`
  et `ctor_field_init` portent un commentaire `//!` qui **est** la raison du
  saut. `thread_locality::seed` voulait l'inverse (les natives seules) : sa
  boucle s'écrit désormais en filtre, sans `continue` inversé.
- **2026-09-30** — **Deux titres de section pour une même section.** Le dépôt
  s'était scindé entre `//! # Direction of conservatism` (12) et
  `//! # Which way it errs` (8) sur le même contenu — le défaut par défaut, les
  deux échecs qu'il échange. Un lecteur qui grep une des deux graphies perd la
  moitié des sites : c'est la *redite* du chantier, appliquée à la structure du
  `//!`. Unifié sur **`# Which way it errs`**, la forme la plus courte et la plus
  proche de la doctrine (`CLAUDE.md` §7 : « Say *which way* "conservative"
  runs »), et la seule des deux qui pose une **question** — le style des
  meilleurs titres du dépôt (`# Why a door`, `# What it does not own`).
  `axle_hir_facts` et `axle_sema` sont maintenant d'accord ; aucun autre fichier
  touché.
- **2026-09-30** — **Une montée vers un point fixe sans plafond, et le dernier
  check qui re-déclarait « fonction utilisateur ».** Une passe de cohérence
  `@coherence` (lecture seule, deux noyaux balayés) a rendu sept constats ; deux
  ont été suivis. **`returns_fresh::compute`** bouclait jusqu'à stabilité sans
  aucune borne : une marche qui ne converge pas — un genre de fonction neuf, un
  treillis non monotone sur une entrée — figeait le compilateur sans le moindre
  diagnostic. La porte `dataflow::iterate_to_fixpoint` possède le plafond, le
  drapeau `converged` et la lecture `widened()` qui nomme l'état tronqué pour ce
  qu'il est ; le passage par elle rend la terminaison **structurelle** au lieu de
  dépendre de la monotonie de l'étape. Le run tronqué est gardé, comme `dce` :
  une montée tronquée a prouvé *moins*, et tout lecteur interroge
  `caller_solely_owns`, donc le coût est une liaison non libérée — jamais un
  double free. **`ctor_field_init`** était le seul des quinze checks à recoder
  `for f in &program.functions` plus `if f.is_native { continue }` là où tous ses
  voisins passent par `harness::for_each_user_function` ; le saut des natives est
  désormais défini en un endroit, et la raison — un constructeur natif a un corps
  vide qui ferait rapporter chaque champ requis comme non assigné — est passée
  sur le `check` lui-même. Les cinq autres constats sont soit des entrées
  neuves (**COH6-1**, **COH6-2**), soit des portes trouvées mais dont l'adoption
  coûte plus que la boucle locale (« Écartés, assumés »).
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
- **2026-09-30** — **L'axe « dé-verboser les commentaires » est épuisé, et c'est
  un résultat, pas un abandon.** Cinq balayages mécaniques sur les six crates du
  chantier, chacun avec sa mesure :
  1. **docs qui reformulent la signature** (`/// Returns the …`, `/// Whether …`)
     — 74 occurrences, dont la quasi-totalité est **légitime** : elles nomment la
     *provenance* du prédicat (quelle analyse l'a prouvé), que le nom ne peut pas
     porter. La plupart vivent hors des cinq crates.
  2. **fonctions privées mortes** (nom déclaré une fois, jamais appelé) — **0**.
     Attendu : `cargo clippy -- -D warnings` est dans la définition de fini.
  3. **fenêtres de 8 lignes dupliquées** — 2 502, toutes de l'idiome Rust
     (`for … { let Some(x) = … else`, les `match` de dispatch), pas de la
     copie-colle. Aucune paire à extraire.
  4. **runs de commentaires ≥ 3 lignes dans un corps** — 2 956 ; les plus longs
     (jusqu'à 32 lignes, `stdlib_class/synthesize.rs`) portent chacun un *pourquoi*
     réel : les couper détruirait du raisonnement. Ce que CONV-029 demande là
     (déplacer le paragraphe sur l'item) est un gain de **placement**, pas de
     lignes — il ne se fait pas à la chaîne.
  5. **commentaires dont chaque mot réapparaît dans la ligne de code suivante**
     — 6, toutes des continuations de commentaire multi-lignes ou une identité
     algébrique (`base ≥ 0 ⟺ κ0 − base ≤ 0`).
  Conclusion : la redite mécaniquement traçable n'existe plus dans ce dépôt. Le
  gain de lignes ne viendra pas d'une passe sur les commentaires mais d'un
  changement de structure — c'est-à-dire des lots FLAT-*, qui demandent un build.
- **2026-09-30** — **La classe « un fait sur une table programme *et* sur un
  nœud » est bornée, et elle est close.** Le dossier `may_throw` a fait chercher
  s'il y avait un troisième porteur double. Balayage des 44 champs de collection
  d'`HirProgram` contre les champs d'`HirFunction`, `HirLocal` et `HirParameter` :
  **aucune collision de nom ni de fait** hors les trois déjà connues — **HIR-03**
  (`call_site_unwind_cleanups` / `UnwindEdge`, l'`@arch` en vol), **HIR-09**
  (`inlined_ctor_sites`) et **HIR-10**. Les quasi-voisines sont motivées et non
  des doublons : `nonneg_locals` (drapeau par local) contre `nonneg_values`
  (intervalle par **nœud**), `slot_class` de paramètre (forme de slot ABI) contre
  celui de local (stockage de pile), les deux `nullability` qui portent sur deux
  pointeurs distincts, et `cold_functions` / `purity` / `termination` /
  `address_taken` / `tail_call_sites`, qui n'ont **pas** de jumeau de nœud du tout
  — c'est le patron de la maison. Inutile de re-balayer.
- **2026-09-30** — **Le rapport de passes n'avait aucun lecteur, et le tour de
  répétition aucun conducteur.** `Pipeline::run` / `run_observed` rendaient un
  `PipelineReport` que **les quatre conducteurs du dépôt jettent** ; `PassRun`,
  la table `Vec<PassRun>`, `empty_tally` et le fil de comptage qui la traverse
  n'existaient que pour ce rapport, et `run_to_fixpoint` que pour son champ
  `rounds`. `--emit=pass-timings`, que la doc citait comme son lecteur, n'existe
  pas — et le timing par passe, lui, vit déjà : c'est le `Profiler`.
  L'entrée demandait de trancher entre « retirer la surface morte » et « faire
  adopter la porte par le conducteur qui répète » ; la seconde lecture est
  **dissoute par un fait** — aucun conducteur ne répète
  (`hir_analyses/schedule.rs`, `checks_schedule.rs:243`,
  `transforms_schedule/mod.rs:183,206` appellent tous **une fois**), donc
  « adopter » voudrait dire *ajouter* une boucle, c'est-à-dire une
  fonctionnalité, ce que la session s'interdit. `run` / `run_observed` rendent
  `()` ; le corps de la boucle vit dans `run_observed` et l'indirection
  `run_round` a disparu avec son `tally`. `KernelError::NotConverged` reste —
  le worklist de `dataflow` le lève. `pipeline.rs` : 756 → 553 lignes.
- **2026-09-30** — **Balayage de la surface morte : quatre constats,
  re-établis depuis le code avant écriture.** Un agent `coherence` en lecture
  seule a recensé les `pub fn` / `pub (struct|enum|trait|type)` / `pub (const|static)`
  des six crates du périmètre (3 804 fonctions, 1 072 variantes d'énum), compté
  chaque nom sur tout le dépôt, et contre-vérifié la forme qualifiée
  `Enum::Variante` sur les seuls noms que le comptage nu rate par collision —
  c'est le cas de quatre variantes de `PassId`. La session a **refait le
  comptage ligne à ligne** avant de transcrire : les quatre tiennent
  (**COH7-1**…**COH7-4**), et les deux gros portent un bloqueur de schéma
  (`PassId` et `Reason` sont sur le fil) qu'il ne faut pas sous-estimer.
  Deux catégories sont ressorties **propres** : aucune collision « un même fait
  calculé par deux mécanismes » hors les trois déjà connues (`inlined_ctor_sites`
  = HIR-09, `call_site_unwind_cleanups` = HIR-03, `may_throw` = HIR-10), et
  aucune violation SSOT sur le périmètre (`axle_internal_lint` à zéro constat,
  quatre littéraux `"__axle_*"` tous en `#[cfg(test)]`, aucun
  `#[allow(dead_code)]`). Les 91 `ErrorCode::E0xxx` « sans nommant » sont un
  **faux positif** de la mesure par nom nu : ils sont mintés par le DSL
  `name(...) = E0745` et par le tableau `ALL`, en forme nue. Le rapport a
  d'ailleurs **signalé** `hir_checks/exception_taxonomy.rs` (aujourd'hui
  `axle_hir/src/query/exception_coverage.rs`) comme non
  parsable : c'était le lot FLAT-2 en cours d'écriture, corrigé dans son commit.
- **2026-09-30** — **Les deux exports morts du balayage sont retirés.**
  `StdlibMetadata::lookup_class` et `msg::op::SCALE_OFFSET` avaient chacun
  exactement une occurrence au dépôt : leur définition. Le premier est un
  forwarder `pub` dont les trois frères de la même famille de requêtes sont
  appelés (36 / 62 / 2) et dont `find_class_any_module` couvre déjà le besoin ;
  le second est l'offset d'un `what` qu'aucun site de production ne construit
  (`KernelError::OutOfDomain` n'existe qu'en définition, `Display` et test).
  Les deux entrées `COH7-3` / `COH7-4` partent avec le code.


---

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
