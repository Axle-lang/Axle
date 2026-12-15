# Ronde 3, agent 02 : `!` contre `try expr`, l'avocat du statu quo et des alternatives

Date : 2026-12-15. Rôle : défendre le statu quo (`let raw = readFile(p);`) et comparer les
alternatives au grief réel : « à la lecture, je ne vois pas où ça peut échouer ».

Lecture seule. Aucune commande cargo ni git. Rien écrit hors de ce dossier. Les comptes sont
des `grep` ou un script `python3` lancé sur stdin, marqués « mesuré » ou « estimation ». Les
exemples Axle sont dans `exemples.axle`, à côté de ce rapport. Rien n'est compilé.

Légende : **[CONSTRUIT]** = présent dans le dépôt aujourd'hui, vérifié par lecture ;
**[PROPOSÉ]** = n'existe pas.

---

## 0. Réponse en trois phrases

Le grief est réel au niveau du **site d'appel**, et à moitié couvert au niveau de la **fonction** :
la signature liste déjà l'ensemble qui peut sortir. Le compilateur calcule déjà, site par site, ce
qui est rattrapé et ce qui est propagé ; ce calcul n'est simplement pas exposé au lecteur. Les deux
réponses qui résolvent le grief sans toucher à la syntaxe sont un indice d'éditeur (D) et une
sortie greppable du compilateur (G), et elles lisent les mêmes faits.

---

## 1. Les options

### 1.1 Tableau

| Option | Statut | Ce que le compilateur vérifie | Ce que le lecteur voit | Migration | Risque principal |
|---|---|---|---|---|---|
| **A** statu quo | [CONSTRUIT] | E0005 : chaque appel faillible est rattrapé ou couvert par le `!` de l'appelant | le `! E` de la fonction ; le site, non | 0 | le site reste à deviner sans éditeur |
| **B** `try expr` obligatoire | [PROPOSÉ] | E0005 + refus d'un `try` sans appel faillible | chaque site, dans n'importe quel texte | réécrire chaque site faillible ; réécrire le doc public | double encodage au site et dans la signature |
| **C** `try` facultatif | [PROPOSÉ] | `try` vérifié s'il est écrit, sinon rien | les sites marqués seulement | nul (additif) | deux façons de dire la même chose ; l'absence ne prouve rien |
| **D** indice éditeur `! E` | [PROPOSÉ], ingrédients [CONSTRUITS] | rien de nouveau : l'indice est un affichage | `! IOException` à droite de l'appel, dans l'éditeur seul | code LSP, aucune syntaxe | invisible hors éditeur ; bruit si les sites rattrapés ne sont pas filtrés |
| **E** marqueur postfixe `f(x)!` / `f(x)?` | [PROPOSÉ], réouvre deux refus [CONSTRUITS] | à définir | le site, greppable | parseur, sema, doc, 8 samples `question_*` | `!` porte déjà le sens « capture » réservé ; `?` est le jeton du ternaire |
| **F** marqueur seulement où la faille est avalée ou convertie | [CONSTRUIT] : c'est `catch` | `catch` et son type | les sites qui absorbent l'échec | 0 | ne dit rien des sites propagés, qui sont la moitié des sites |
| **G** (ma proposition) sortie greppable du compilateur, source inchangée | [PROPOSÉ] | rien de nouveau : la sortie lit `HirFunction.throws` et `caught_here` | une liste `fichier:ligne appel ! E rattrapé/propagé`, hors éditeur | une commande CLI et sa doc | une sortie dérivée : doit lire les mêmes requêtes que E0005 |

Le corps comparé, avec les sept variantes, est dans `exemples.axle`.

### 1.2 Option A, statu quo sans marqueur [CONSTRUIT]

- **Exemple** : `let raw : string = readFile(p);` (`docs/public/errors/error-handling.md` L341-343, où la page dit déjà « the call site carries no marker »).
- **Vérifié** : `check_callee_throws` lit `callee.throws` à chaque site (`crates/2-sema/axle_sema_passes/src/hir_checks/exceptions/exception_check.rs:235-247`) ; `check_throws_set` émet E0005 pour chaque type non couvert (`exception_check.rs:309`). Le contrat est écrit : « Never silent » (`error-handling.md` L82-89, L133-137). La règle est aussi affichée dans le tour (`docs/public/language/tour.md` L1421-1422).
- **Le lecteur voit** : le `! E` de la signature de l'appelant (`load` liste `IOException, ParseException`, `error-handling.md` L341). Il ne voit pas quel site lève quoi : il doit ouvrir la signature de chaque appelé.
- **Migration** : aucune.
- **Risque** : le grief de lecture. Le risque de correction est nul : une faille non déclarée ne compile pas (`error-handling.md` L322-324).

### 1.3 Option B, `try expr` obligatoire [PROPOSÉ]

- **Exemple** : `let raw : string = try readFile(p);` (voir `exemples.axle`, option B).
- **Vérifié** : E0005 inchangé, plus un nouveau refus pour `try` sur un appel non faillible et, à définir, un refus pour un appel faillible sans `try`.
- **Le lecteur voit** : chaque site, y compris la simple propagation. C'est la seule option qui répond au grief dans un texte brut (diff GitHub, `cat`, LLM qui lit le source).
- **Migration** : chaque site faillible reçoit un mot. Le nombre de sites n'est pas mesurable par grep ; l'échantillon de la section 2 donne environ 1,2 site par corps. Il faut réécrire la page publique `error-handling.md` L337-338 et le tour L1421-1422, qui disent « no marker ».
- **Risque** :
  1. **double encodage** : si l'ensemble d'une fonction change, le `try` au site et le `!` de la signature doivent changer tous deux. E0005 le signale, mais on touche deux endroits pour une seule information. C'est le défaut nommé dans `CLAUDE.md` §7 (« two doors for one boundary diverge »). Ronde-2 le relève aussi (`ronde-2/08/rapport.md` L184-189).
  2. **trois sens pour `try`** : le bloc `try { }`, la ressource `try (r : T = init)` et `try expr` (`ronde-2/08/rapport.md` L186-187 ; expert 03, A37 `expert-03-vision.md` L291-292).
  3. **précédence non définie** : `try P::parse(x) catch e …` ne dit pas si le `try` couvre l'appel seul ou l'expression entière.

### 1.4 Option C, `try` facultatif et vérifié s'il est écrit [PROPOSÉ]

- **Exemple** : `let title : string = try call.requirePositional(0, "a title");` à côté d'une ligne sans `try` (voir `exemples.axle`, option C).
- **Vérifié** : un `try` écrit est contrôlé (il faut un appel faillible) ; l'absence n'est pas contrôlée.
- **Le lecteur voit** : une partie des sites. Une absence ne veut rien dire, donc le lecteur doit toujours ouvrir les signatures. Le gain se réduit à la moitié de B, sans sa garantie.
- **Migration** : nulle, additive.
- **Risque** : deux façons de dire la même chose dans le même corpus. C'est le motif que l'expert 03 relève partout (A1, A7 : « deux graphies pour une même chose », `expert-03-vision.md`), et un LLM écrira l'une et lira l'autre. C'est le pire des deux mondes.

### 1.5 Option D, indice d'éditeur `! E` à droite de l'appel [PROPOSÉ, ingrédients CONSTRUITS]

- **Exemple** : source inchangée (option A) ; l'éditeur affiche `⟨! UsageError⟩` après l'appel (`exemples.axle`, option D).
- **Ingrédients déjà là** :
  - le suffixe `! E` d'une fonction est déjà rendu, pour le survol et l'aide à la signature : `error_set_suffix` (`crates/6-tools/axle_lsp/src/hover/render.rs:100-115`), appelé par `signature_from_labels` (`render.rs:139-152`) et par le survol d'un appel (`crates/6-tools/axle_lsp/src/hover.rs:319`, `callable_signature`) ;
  - le fournisseur d'indices est activé (`crates/6-tools/axle_lsp/src/server/capabilities.rs:82`) et routé (`crates/6-tools/axle_lsp/src/server/requests.rs:271-278`) ;
  - le visiteur sait déjà résoudre le callee d'un appel pour les indices de nom de paramètre (`crates/6-tools/axle_lsp/src/inlay_hints.rs:146-170` visiteur ; `:184-220` `collect_param_hints`, qui traite `Function` et `Method`).
- **Ce qui manque** :
  1. une famille `throws` dans `inlay_hints.rs` : la doc du module (`:3-30`) et `lib.rs:35` ne listent que trois familles (types de `let`, paramètres de lambda, noms de paramètres) ;
  2. un filtre : l'indice ne doit pas apparaître sur un site déjà rattrapé. Il faut suivre les cadres `try`/`catch` dans le visiteur, puis appeler `caught_here` (`crates/0-base/axle_hir/src/query/classes/exception_coverage.rs:77`). Le visiteur n'a pas de pile de cadres aujourd'hui.
- **Vérifié** : rien de nouveau. L'indice n'est pas une garantie.
- **Ce qu'il affiche** : la part de l'ensemble qui sort **de ce site** (non rattrapée), pas tout l'ensemble de l'appelé. Ainsi `insert` n'affiche que `StoreFailure`, `InvalidTitle` étant rattrapé ligne 38.
- **Le lecteur voit** : l'ensemble, à l'endroit de l'appel, mais **seulement dans l'éditeur**. Il ne le voit pas dans un diff, un `cat`, une revue GitHub ni un LLM qui lit le texte.
- **Migration** : code LSP, environ 60 lignes dans un fichier de 364 lignes (`inlay_hints.rs`), donc sous le plafond de 450 (CONV-017).
- **Risque** : sans le filtre, l'indice affiche `! E` sur des appels rattrapés, ce qui induit en erreur. Et l'indice ne s'applique pas à la relecture hors éditeur, qui est justement le cas que l'expert 03 vise (A37).

### 1.6 Option E, marqueur postfixe `readFile(p)!` ou `readFile(p)?` [PROPOSÉ, réouvre deux refus]

- **Exemple** : `let raw : string = readFile(p)!;` ou `readFile(p)?;` (`exemples.axle`, option E).
- **Vérifié, forme `!`** : le parseur **refuse déjà** un `!` postfixe, avec un message nommé : « capturing a fallible expression's outcome with a postfix `!` is not supported » (`crates/1-frontend/axle_parser/src/messages.rs:203-210`, refus au site `expressions/mod.rs:237-238`). Le test `read()!` le fixe (`crates/1-frontend/axle_parser/src/expressions/tests.rs:409-412`). La raison écrite est que le `!` postfixe est « la surface réservée pour capturer le résultat d'une expression faillible dans une valeur de type Result, que ce transporteur n'est pas construit ». Adopter E, c'est lever une réservation de sens, pas ajouter une option.
- **Vérifié, forme `?`** : refusé (`messages.rs:211-213`, `expressions/mod.rs:152-160`, qui dit qu'un `?` de propagation est refusé « rather than left to the ternary that shares this token »). Le ternaire est dans le parseur (`crates/1-frontend/axle_parser/src/expressions/infix.rs:23`, `Token::Question => self.parse_infix_ternary`) et son jeton est partagé avec `?.` et `??` (`crates/1-frontend/axle_parser/src/operator.rs:22`, `:27`). La page publique dit déjà « Postfix `?` for propagation : Refused » (`error-handling.md` L855), et le même passage explique que `?` n'appartient pas à la famille de l'absence (L347-350).
- **Pas de collision avec une assertion non-nulle** : le langage n'en a pas (recherche sur `tour.md`, aucun opérateur `x!` de ce genre). Le seul vrai conflit est la réservation de capture et le ternaire.
- **Le lecteur voit** : le site, greppable (`)!`, `)?`).
- **Migration** : parseur, sema (le marqueur doit être lu et vérifié), doc publique (`error-handling.md` L347-350 et L855), 8 samples `tests/samples/compile_fail/exceptions/question_*.axle` (ronde-2 L36), et les samples du marqueur `!` à créer.
- **Risque** : réouvre deux refus décidés. Il double le défaut de B (marqueur au site plus signature). Et `!` se lit « non » dans une expression : l'expert 03 le dit (A4), même si l'argument de lecture tient mieux pour une signature que pour une expression.

### 1.7 Option F, marqueur seulement où la faille est avalée ou convertie [CONSTRUIT : c'est `catch`]

- **Exemple** : `Priority::parse(…) catch e : InvalidPriority => throw UsageError(e.message);` (`exemples.axle`, option F). Dans la forme construite, c'est `expr catch e { … }` (`error-handling.md` L352-383 ; parseur `expressions/mod.rs:176`).
- **Vérifié** : le handler doit produire une valeur ou sortir (`error-handling.md` L358-365).
- **Le lecteur voit** : les sites où l'échec est absorbé ou converti. Dans `add.axle:28-40`, ce sont les deux `catch` (lignes 31 et 38), qui sont déjà des marqueurs.
- **Migration** : 0.
- **Risque** : F ne dit rien des sites **propagés**, qui sont la moitié des sites (voir section 2). F n'ajoute rien au statu quo : c'est le statu quo vu côté rattrapé. Il faut le dire dans la doc, pas en créer un second.
- **Décompte** (grep, estimation) : `tests/samples/compile_pass` contient 781 lignes `catch` et 312 `throw` ; `scratchpads/08` en contient 41 `catch` et 28 `throw`.

### 1.8 Option G (ma proposition), sortie greppable du compilateur, source inchangée [PROPOSÉ]

- **Exemple** : la sortie est simulée, en fin de `exemples.axle`. Une commande (nom non choisi, par exemple `axle check --explain-throws`) listerait un site par ligne : `add.axle:29  call.requirePositional  ! UsageError  propagé`, etc.
- **Ce qu'elle lit** : `HirFunction.throws` (`crates/0-base/axle_hir/src/program/model/functions/function.rs:69`) pour l'ensemble de l'appelé, et `caught_here` (`exception_coverage.rs:77`) pour savoir si le site rattrape. C'est exactement ce que lisent `check_callee_throws` (E0005) et la passe d'appels (`crates/2-sema/axle_sema_facts/src/call/graph/from_hir.rs:315-325`, `note_site`). Le fichier `exception_coverage.rs:1-12` dit d'ailleurs que les deux lecteurs doivent partager les mêmes requêtes : G respecte cette règle.
- **Vérifié** : la sortie ne peut pas dire autre chose que E0005, parce qu'elle est dérivée des mêmes requêtes.
- **Le lecteur voit** : un site par ligne, sans éditeur, greppable, joignable à une revue.
- **Migration** : une sous-commande et sa doc. Aucun programme ne change.
- **Risque** : une sortie dérivée se désynchronise si elle relit une autre requête. D'où la contrainte ci-dessus. Son gain est réel mais limité à qui lance la commande.
- **Bonus à considérer** : une règle « `!` déclaré jamais levé » (membre inutile). Ronde-2 accepte les membres redondants (`ronde-2/08/rapport.md` L56-59). Un lint qui les signale rendrait la signature plus fiable comme résumé.

---

## 2. Le grief est-il réel ?

### 2.1 Méthode et chiffres (mesuré par grep ou script, sans compilation)

Décomptes des déclarations `fn nom(` et des signatures faillibles (`) … ! Majuscule`), sur les fichiers `.axle` de chaque corpus. Script `python3` sur stdin, aucun fichier écrit.

| Corpus | Déclarations `fn` | Dont faillibles | Part |
|---|---|---|---|
| `tests/samples/compile_pass` | 6 262 | 603 | 9,6 % |
| `syntax-dx/scratchpads` (non compilés) | 684 | 200 | 29,2 % |
| `crates/5-stdlib/axle_stdlib/axle` | 1 138 | 232 | 20,4 % |
| `examples/` | 158 | 0 | 0 % |

Limites : `compile_pass` contient des fixtures (certaines déclarent `!` pour tester E0005) ; les scratchpads ne sont pas compilés ; un `fn` dans un commentaire est compté. Ordre de grandeur fiable à quelques points près. Le total de la stdlib (232) recoupe `ronde-2/08/rapport.md` L157.

Grep de contrôle : les signatures faillibles se lisent sans faux positif sur les expressions. `\)\s*:[^{;=]*!\s*[A-Z]` donne 602 lignes dans `compile_pass`, et `[^=!<>]!\s*[A-Z]\w*\(` (un `!` suivi d'un appel) donne 0. L'argument « `!` ne se cherche pas » (expert 03, A4) est donc faux pour la **signature**, et vrai seulement pour l'expression. L'appel faillible, lui, ne se trouve pas par grep : il faut le compilateur.

### 2.2 Échantillon de 10 corps réels

- **Source** : `syntax-dx/scratchpads/08_outil_cli_projet/src/**/*.axle`, non-test. Les 88 corps sont classés par chemin puis par ligne ; **les 10 premiers** sont pris, sans sélection.
- **Méthode** : comptage des appels dont le nom est une fonction faillible du corpus scratchpads (128 noms). Heuristique par nom, donc **estimation** ; les appels au nom ambigu ont été vérifiés à la main. Le contrôle « rattrapé » est lu à la main : `catch` sur la même ligne ou sur la suivante.
- **Résultat** :

| Corps (fichier:ligne) | Appels faillibles | Rattrapés sur place | Propagés (couverts par le `!` de l'appelant) | Non couverts, non compilés |
|---|---|---|---|---|
| `add.axle:12` `dueDateOf` | 1 | 1 (L12, `catch` même ligne) | 0 | 0 |
| `add.axle:28` `run` | 4 | 2 (L31, L38) | 2 (`requirePositional`, `dueDateOf`) | 0 |
| `done.axle:14` `selectorOf` | 1 | 1 (`i64::parse`, `catch` même ligne) | 0 | 0 |
| `done.axle:24` `resolve` | 0 (3 `throw`) | 0 | 0 | 0 |
| `done.axle:47` `run` | 3 | 0 | 3 | 0 |
| `done.axle:55` `seeded` | 3 (`insert`) | 0 | 0 | **3** |
| **Total (5 corps sur 10 avec un appel faillible)** | **12** | **4 (33 %)** | **5 (42 %)** | **3 (25 %)** |

- **Correction** : un premier passage par script annonçait 2 rattrapés et 0 sur `add.axle:28`, parce qu'il ne regardait pas le `catch` de la ligne suivante. La lecture à la main donne 4.
- **Le cas `seeded`** : la fonction n'a pas de `!`, appelle `store.insert(…)` trois fois, et `insert` lève `InvalidTitle` (`src/store/memory_store.axle:17`). Selon la règle du langage (`error-handling.md` L322-324), c'est une E0005 si on compile. Le scratchpad n'est pas compilé : c'est une faille d'écriture non vérifiée.
- **Ce que le lecteur doit faire** : pour les 5 propagés et les 4 rattrapés, le `! E` de l'appelant (quand il existe) répond à « où ça peut sortir » au niveau de la fonction. Pour répondre au niveau du site, il faut ouvrir la signature de chaque appelé. Dans `run` (`add.axle:28`), la signature liste `UsageError, StoreFailure` ; le lecteur doit savoir que `requirePositional` lève `UsageError` et que `dueDateOf` lève `UsageError`, ce qui demande deux ouvertures pour deux sites.
- **Lecture** : le grief est réel pour un lecteur qui cherche le site (environ 2 à 4 ouvertures de signature par corps faillible). Il est atténué par le `! E` de l'appelant, qui répond déjà au niveau de la fonction. Le compilateur, lui, ne laisse passer aucun site non couvert (E0005) ; le risque n'est donc pas la faille, c'est le temps de lecture.

### 2.3 Estimation du nombre d'appels faillibles dans le corpus

Non mesuré : compter les appels faillibles d'un corpus demande le compilateur, et les comptes par grep ne voient pas les appels. L'échantillon donne 12 sites sur 10 corps, soit 1,2 par corps. C'est une **estimation** d'un seul projet, qui ne suffit pas à chiffrer une migration de B.

### 2.4 Ce que la grep de la synthèse n'établit pas

`axle check --receipts` (cité par `syntax-dx/SYNTHESE.md` L82 comme réponse à la greppabilité) n'existe pas : zéro occurrence dans `crates/` et `docs/` (vérifié, `grep -rn receipts crates docs`). Le grief de greppabilité n'est donc pas traité par un outil existant, ce que ronde-2 avait noté (`ronde-2/08/rapport.md` L193-194). G est la réponse qui peut tenir cette promesse.

---

## 3. Ce qui existe déjà

### 3.1 Le compilateur sait déjà quels appels peuvent lever : [CONSTRUIT]

- **Ensemble par fonction** : `HirFunction.throws: Vec<HirType>` (`crates/0-base/axle_hir/src/program/model/functions/function.rs:69`).
- **Fait « peut sortir »** : `HirFunction::may_throw()` (`crates/0-base/axle_hir/src/program/model/functions/function_methods.rs:265`), projeté par `HirProgram::may_throw_for` (`crates/0-base/axle_hir/src/program/query/queries.rs:41`) ; calculé par `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/may_throw.rs` (le commentaire de tête, L1-25, décrit le fait).
- **Contrôle de couverture par site** : `check_callee_throws` (`exception_check.rs:235-247`) lit l'ensemble de l'appelé à chaque appel ; `check_throws_set` (`:309`) émet E0005. Code E0005 : `crates/2-sema/axle_sema_core/src/error/msg/exception.rs:10-38` ; catalogue `docs/internal/errors/catalogue.md:53` (« live ») ; texte utilisateur `docs/internal/errors/codes/types-and-members.md:50`.
- **Couverture par site, partagée** : `caught_here(declared, catch_stack)` (`crates/0-base/axle_hir/src/query/classes/exception_coverage.rs:77-84`) est le prédicat « cet appel est entièrement rattrapé ici ». Il est utilisé par la passe d'appels (`crates/2-sema/axle_sema_facts/src/call/graph/from_hir.rs:322`) et `note_site` range chaque site dans `covered` ou `tainting` (`from_hir.rs:315-325`).
- **Le survol affiche déjà l'ensemble** : `error_set_suffix` (`crates/6-tools/axle_lsp/src/hover/render.rs:100-115`). Survoler l'appel donne `! IOException`.

### 3.2 Ce qui manque pour que le LSP l'affiche au site

1. **Le fait n'est pas sur le nœud d'appel.** `HirCallExpr` (`crates/0-base/axle_hir/src/expr/payloads/call.rs:8-23`) porte `target`, `args`, `callee_span`, `effect`. `CallEffect` (`crates/0-base/axle_hir/src/expr/calls/call_effect.rs:53-173`) n'a aucun champ d'exception. `CallSiteFacts` (`call_effect.rs:127-135`) porte les nettoyages de déroulement et les bornes, pas le verdict de rattrapage. Le fait « ce site rattrape-t-il » existe donc **par fonction et par ensemble** (`note_site`), pas **par nœud**. Pour l'indice, ce n'est pas nécessaire : `HirFunction.throws` suffit, et `caught_here` est appelable par le LSP avec une pile de cadres. Pour G et une lecture stable, ce serait une nouvelle étape de sema (un fait par appel), donc de l'écriture à un seul endroit (CONV-040).
2. **Le visiteur LSP ne suit pas les cadres `try`/`catch`.** `EdgeScan` dans sema le fait (`from_hir.rs:315`) ; le visiteur d'indices ne le fait pas (`inlay_hints.rs:146-170`).
3. **Pas de famille `throws`** dans `inlay_hints.rs` (les trois familles sont documentées en `:3-30` et `lib.rs:35`).

Ces trois points sont bornés. Aucun n'exige de changer la syntaxe ni le langage.

### 3.3 Ce que disent les sources de l'arbitrage

- **Synthèse** : `!` gardé, « Le grief de lecture se traite par un indice LSP **à construire** » (`syntax-dx/SYNTHESE.md` §4, L315). R10 propose le refus nommé E0834 pour les types de fonction avec `!` (`SYNTHESE.md` L235-250), ce qui ne change pas ce débat.
- **Ronde-2, `!` contre `try`** : trois raisons (double encodage, trois sens de `try`, contrat public), et une quatrième : « le cas moteur disparaît » grâce à `removeAt` qui rend `T | null` (`ronde-2/08/rapport.md` L184-189). Cette quatrième raison ne couvre que les `removeAt`, pas les environnements (I/O, parse, réseau) qui restent ~232 signatures.
- **Expert 03** : `try expr` au site, `throws` au lieu de `!`, « le minimum à défendre reste `try expr` au site d'appel » (`expert-03-vision.md` c.3 L456-488 ; (f) L1000-1012 ; (g) L1044-1046). Son argument principal est de lecture : « une relecture localise l'échec sans ouvrir la signature ». C'est juste, et c'est exactement ce que G et D donnent sans toucher la syntaxe, sauf pour la relecture hors éditeur.
- **Mémoire de projet « Error model »** : `throws` a été retiré par décision de l'utilisateur et `!` est la forme retenue. Une réouverture est une décision à prendre, pas un défaut à corriger.
- **Registre des décisions** : `.claude/audit/decisions/README.md` L15-31 n'a **aucune ligne pour `!` contre `try`**, alors que la règle de la page (L36-40) demande une fiche quand « la proposition survivrait à la décision » : c'est le cas (expert 03 la reprend). La décision n'existe que dans la ronde-2 et la synthèse. C'est une lacune à combler, et `surface-refusals-2026-11.md` n'en parle pas.

### 3.4 Ce que la doc publique promet déjà

- « Because the signature is the whole contract, the call site carries **no marker** » (`error-handling.md` L337-338).
- La table des trois façons de traiter un échec (`tour.md` L1421-1423) : catch inline, propagation sans marque, bloc `try`.
- `error-handling.md` L821-834 signale déjà le `catch e : Exception { }` silencieux comme piège. C'est un point de F, déjà documenté.

Changer ces lignes est un changement public (CONV-035) : il faut le CHANGELOG et le doc tree dans le même commit.

---

## 4. Exemples

`syntax-dx/ronde-3/02/exemples.axle` reprend, mot pour mot, `run` de `add.axle` (lignes 28-40) et `dueDateOf` (lignes 11-17), puis écrit ce même corps dans les options A à G. Le fichier ne compile pas et signale les formes non construites : le parseur n'accepte que `expr catch e { … }` (`expressions/mod.rs:176`), alors que l'extrait du scratchpad utilise `catch e : T => …`.

Lecture comparée : la version A est la plus courte à relire ; la version B est la seule où chaque site se voit ; F est la version A avec ses deux marqueurs déjà présents ; G n'ajoute rien au texte et produit une liste.

---

## 5. Verdict

1. **Classement** : A enrichi de G et D (sans syntaxe) > B (seule option qui répond dans un texte brut, mais double encodage et migration) > F (déjà construit : `catch`, à documenter) > C (deux façons de dire la même chose) > E (réouvre deux refus).
2. **Recommandation** : garder `!` et A. Construire D (famille `throws` dans `inlay_hints.rs`, filtrée par `caught_here`) et G (sortie greppable lisant les mêmes requêtes que E0005). Inscrire la décision dans `.claude/audit/decisions/README.md`, qui n'a pas de ligne pour elle.
3. **Ce qui me ferait changer d'avis** : une revue réelle (pas supposée) où un site faillible est manqué malgré D et G ; un besoin de lecture hors éditeur que G ne couvre pas (diff, revue, LLM) : dans ce cas B, et pas C ; une mesure du corpus utilisateur qui dépasse de loin l'estimation de 1,2 site par corps.
4. **Ce qui n'est pas fait** : aucune compilation, aucun lancement du LSP, aucune mesure du nombre exact de sites d'appel faillibles. Les chiffres de la section 2 sont des estimations.
5. **Corrections aux sources** : `receipts` n'existe pas (SYNTHESE L82) ; « `!` ne se cherche pas » est faux pour la signature (602 hits) ; le scratchpad 08 contient une faille E0005 non compilée (`seeded`).
