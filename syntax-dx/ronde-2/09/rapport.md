# Relecture hostile de `syntax-dx/SYNTHESE.md` (round 2, relecteur 09)

Périmètre : les 375 lignes de `syntax-dx/SYNTHESE.md`, relues en entier. Sources ouvertes : `.claude/audit/decisions/` (README, `2026-11-23-syntax-review-v0.23.md`, `surface-refusals-2026-11.md`), `docs/public/language/tour.md`, `docs/public/concurrency/` (5 pages), `docs/public/errors/errors.md` et `error-handling.md`, `docs/internal/errors/failure-transport.md` et `README.md`, `docs/internal/language.md`, les visions 01 à 10 (Top 10 de 01 et 05 lus en entier, le reste par grep ciblé), les exemples `examples/tetris` et `examples/snake`, `crates/5-stdlib/axle_stdlib/axle/numeric/math.axle`.

Révision de référence : les citations `tour.md L…` sont celles de **HEAD** (`578144a8b3`). L'arbre de travail a des modifications non commitées sur `tour.md`, `simd.md` et `structs-copy-and-own.md` (voir G-19).

**Comptes : 9 bloquants, 33 gênants, 18 cosmétiques ; 60 trouvailles.**

Catégories : (a) contradiction interne ; (b) fait faux sur le dépôt ; (c) mélange de concepts ; (d) recommandation qui contredit une décision ou un refus sans le dire ; (e) chiffre non sourcé ou faux ; (f) numérotation ou renvoi cassé ; (g) attribution d'expert.

« Registre » = `.claude/audit/decisions/`. « Construit » = présent dans le code ou la doc publique.

---

## 1. BLOQUANTS

| # | Cat. | Ligne | Citation exacte (courte) | Pourquoi c'est faux ou incohérent | Correction proposée |
|---|---|---|---|---|---|
| B-1 | (b) | 21-22 ; 279 | « `docs/internal/overview/north-star.md` … **n'existe pas** » ; table §5 : « **oui**, relu » | Faux. `docs/internal/north-star.md` existe (9,9 Ko). `docs/internal/language.md` le lie en relatif (L5, L48, L79). Seul le chemin `overview/` est absent. Les visions 04, 05, 07, 08, 09 et 10 citent cette page comme lue. §0 et §5 affirment l'absence sur une vérification que le texte prétend avoir faite. | Écrire « le chemin `overview/` est absent ; la page est `docs/internal/north-star.md` ». Retirer « trois experts le signalent » : seuls 01 et 03 nomment ce chemin, et 01 avoue ne pas l'avoir lu. |
| B-2 | (b) | 192 | « `if` est une **expression** (décision D8 du v0.23) » | D8 du registre = `==` strict et `===` supprimé (décisions L1223, L1242). Le `if`-expression est **D11** (L1226), statut « Open, decided (§869) » (L1245), non construit : le `?:` est encore parsé. Le texte présente une décision ouverte comme tranchée et lui donne le mauvais numéro. | « décision D11 du v0.23 : ouverte, non construite ». |
| A-1 | (a) | 138 ↔ 328 | R5 : « Appeler une `async fn` sans mode est refusé » ; Q3 : « `await f(x)` sur une `async fn` suffit » | Contradiction directe, que l'utilisateur a relevée. Le construit va dans le sens de Q3 : `let f : Future<string> = greet("world");` est « registered: the body has not run » (`async.md` L37). `await partA(x)` est l'écriture de `tour.md` autour de L1615-1626. R5 retire donc un usage documenté sans le signaler comme rupture. « répond à l'objection du 01 » (L139) ne dit pas que la solution casse `async.md` L37. | Garder Q3. Si l'on veut refuser l'appel nu, l'écrire comme changement cassant, avec la migration de `async.md` L37 et des samples. |
| A-2 | (a) | 126-134 ↔ 326 | R5 : « `await all(hs)` … un handle stockable » ; Q1 : « `await all(hs)` rend `T[]` » | Contradiction interne. Construit : `let results : i32[] = await all futures;` donne une valeur (`async.md` L121-122). Le handle est `Async::all(…)` (`async.md` L130). L'erreur vient de la vision 07 (L388 : « `await all hs` inchangé (`Future<T>[]` → `Future<T[]>`) »), que R5 suit et que Q1 ne suit pas. | Table R5 : `await all(hs)` rend `T[]` ; `Async::all(hs)` rend un handle. Signaler que 07 décrit le contraire du construit. |
| A-3 | (a) / (d) | 127 ; 141-144 ; 312-313 | R5 : « `thread f(a)` … `Future<T>` » ; « Ma proposition garde les deux types de handle » ; §7 : « les types ne changent pas » | Si `thread f(a)` rend `Future<T>`, `Thread` n'est plus un handle, et R5 supprime `.join()` et `Thread::run`/`create`. Le registre (README, ligne « Concurrency model ») range « `Thread` as a second handle » parmi les modèles **construits**. Le texte dit « garde » et supprime à la fois. | Choisir explicitement : `Thread` reste un handle (la table doit le rendre), ou il disparaît (le dire, et le compter comme rupture). |
| A-4 | (a) | 199-200 ↔ 343 | R11 : « Une façade `mod.axle` plus un `use` par module » ; Q18 : « `pub(crate) use` ne peut pas élargir, **donc pas de ré-export** » | Une façade est un ré-export. Le « donc » ne suit pas, et les deux propositions se contredisent. | Dire que `pub use` ré-exporte à la visibilité écrite (ce que Q18 décrit aussi), et supprimer « donc pas de ré-export ». |
| C-1 | (c) | 148 (R6) | « `fn read(path : string) : Bytes ! IoError, parks` » | Deux axes dans une clause. `! E` est la voie d'exception, **déclarée**. `parks` est la suspension d'une tâche, propriété d'un appel, et E0767 la refuse dans un corps `async` (`errors.md` L152 ; `async.md` L576). R6 l'**infère** à l'intérieur d'un module (L149-150) alors que `!` est déclaré : deux disciplines sur une seule clause. C'est exactement le mélange que l'utilisateur a signalé. | Sortir `parks` de la clause `!`, avec sa propre règle (déclaration aux frontières ou attribut), et ne pas l'inférer là où `!` est déclaré. |
| C-2 | (c) | 330 (Q5) | « `! IoError, TimeoutError, ChannelDrained, Interrupted, parks` » → « `effects NetFailure = IoError, TimeoutError, ChannelDrained;` » | La famille nommée ne contient que des exceptions, et la signature garde `parks` dans la même clause. La synthèse ne dit pas où `parks` va après la factorisation. Le mot « effets » couvre ici deux choses distinctes. | Une famille ne désigne que des types d'exception ; `parks` a une place à part. |
| D-1 | (d) | 199 (R11) | « Par défaut **privé au fichier** » | Décision construite par type. Membre non marqué : privé dans une `class`, ouvert dans une `struct` ou un `enum` (registre, README, ligne « A field owns what its type says », « built »). `tour.md` L1122-1141 et `concept-index.md` L36 le décrivent. `pub(file)`, `pub(crate)` et `pub(derived)` existent déjà. R11 remplace un défaut construit sans le dire ; §4 L267 renvoie à « derrière une édition » sans citer la décision. | Présenter comme changement de défaut construit, avec migration, et citer le registre. Nommer `pub(file)`, déjà présent. |

---

## 2. GÊNANTS

| # | Cat. | Ligne | Citation exacte (courte) | Pourquoi c'est faux ou incohérent | Correction proposée |
|---|---|---|---|---|---|
| G-1 | (c) | 62 | « Sans perte de valeur (élargissement, entier vers flottant) » : `n as f64` | `tour.md` L743-748 : `i32 → f64` est implicite, mais `i64 → f64` « need a spelling ». L'entier large vers flottant **perd** des valeurs. La synthèse le reconnaît entre parenthèses, mais range la ligne sous « sans perte ». | Séparer « élargissement exact (implicite) » de « entier large vers flottant (perte de précision, à épeler) ». |
| G-2 | (b) | 66 | « `x.trunc()`, `x.floor()`, `x.round()` puis `i32::exact` » | Noms non construits. Construit pour les scalaires : `truncToInt()`, `floorToInt()`, `ceilToInt()` (`math.axle` L368-493), et `round()` (`tour.md` L740). `x.trunc()` n'existe que pour les vecteurs SIMD (`simd.md` L200). `T.exact` n'accepte que des entiers (`tour.md` L781) : le type rendu par `x.trunc()` n'est pas dit. Les noms construits ne figurent pas dans « disparaissent » (L70). | Utiliser les noms construits, ou écrire le type de retour ; et ajouter `truncToInt`/`floorToInt`/`ceilToInt` à la liste de ce qui disparaît si on les remplace. |
| G-3 | (e) | 71-72 | « 574 fichiers contiennent `as` » | La vision 10 (L978) écrit « environ 574 échantillons qui contiennent un `as` vers un type entier ». La synthèse élargit à tout `as`. « dont beaucoup d'élargissements » n'a pas de source. | Reprendre la portée de 10 (`as` vers entier) et marquer le reste « à compter ». |
| G-4 | (b) | 85 | « Contrat : `@noalloc`, `@local`, `@inline(must)`, `@vectorize(must)` » | `@noalloc` et `@local` n'existent ni dans `crates/` ni dans `docs/public/` (`git grep` vide). Non marqués comme propositions. | Marquer « (à créer) ». |
| G-5 | (b) | 89 ; 263 | « `axle check --receipts` liste … le verdict » ; « se traite par `axle check --receipts` » | Inexistant (`git grep -- '--receipts'` vide). §4 s'en sert comme argument pour garder `!`. | Marquer « (à créer) » ; ne pas l'utiliser comme argument de décision. |
| G-6 | (b) / (c) | 92-93 | « La clause `@overflow(wrap \| saturate \| trap)` … s'y range comme **contrat** » | Inexistant dans le dépôt. Et ce n'est pas un contrat : c'est un mode de sémantique arithmétique qui change le résultat, sans verdict de refus. | Classer à part (mode de sémantique), marqué « à créer ». |
| G-7 | (b) | 86 | « **Forme** … jamais refusée » : `@repr(C)`, `@align(32)`, `@link(…)`, `@target(…)` | Faux pour deux d'entre eux. `@target` est un prédicat de compilation refusable (E0757, `errors.md` L128). `@link` sur une méthode est refusé (`errors.md` L692). `@repr` et `@align` n'existent pas. | Retirer « jamais refusée » ou le restreindre au verdict de programme. |
| G-8 | (c) | 85-93 | R3 : `@wait` (suspension, axe de R6) « est supprimée ou classée » ; `@target` en Forme ; `@overflow` en Contrat | Trois axes dans un même tableau. `@target` sélectionne du code à la compilation, `@overflow` est un mode arithmétique, `@wait` relève de la suspension, qui est l'axe de R6. Aucun n'a sa place dans « Contrat / Forme / Indice ». | Ajouter les catégories manquantes, ou sortir ces annotations du tableau, avec une ligne par cas. |
| G-9 | (b) | 157-158 | « E0033 dans le registre, D2 du v0.23 jamais construit » | D2 est `mut` (registre, §4.1 L1217). La décision de `extends`/`implements` est **D3** (L1218), statut « Partial » (L1237). E0033 est construit (`errors.md` L95 ; `tour.md` L122-125). | « D3 du v0.23, partiel : `extends` est parsé et E0033 est construit ». |
| G-10 | (e) | 159-160 | « trois voix sur quatre contre `with` » | §4 L266 : 01 contre 03, 04, 05, 08. C'est quatre contre une. | « quatre voix contre une ». |
| G-11 | (d) | 162-165 | « Je recommande de la supprimer » (conformité structurelle) | La décision D4 (L1219 ; statut L1238) retire déjà la conformité structurelle. R7 la présente comme nouvelle et « à toi » sans citer D4, alors que §3 dit que le registre a tranché. | Citer D4, et séparer « décidé » de « reste à migrer la stdlib ». |
| G-12 | (d) | 191 | « Le ternaire `c ? a : b` disparaît » | D11 (remède 2) garde `?:` en sucre pendant la migration (« kept as sugar … the least of evils »). R10 supprime sans migration. | Aligner sur D11, ou dire que la synthèse rompt avec D11. |
| G-13 | (b) / (d) | 216 | `@repr(C)`, `@repr(C, packed)`, `@align(N)`, `sizeof<T>()`, `offsetof<T>(f)` | Le mécanisme construit est `extern "C"` : « Declare it `extern "C"` to make its size a contract » (E0752, `errors.md` L123). La syntaxe construite est `offsetof(T, f)`. `@repr` et `@align` n'existent pas. R13 duplique sans le dire. | Présenter `@repr(C)` comme alternative à `extern "C"` à trancher, et corriger la syntaxe de `offsetof`. |
| G-14 | (a) | 221 ↔ 345 | « À vérifier avant : `i32<0..N>` contre `i32 in 0..N` » ; Q20 : « `i32<1..=MAX>` » | `i32<0..28>` est construit (`tour.md` L285 ; E0821, `errors.md` L201). Q20 pose une troisième forme (`..=`) comme acquise, R13 dit qu'il faut encore choisir. | Dire que la forme bornée existe, et trancher la forme de Q20 dans R13. |
| G-15 | (b) / (g) | 268 | « `Duration` typé \| 09, 02 \| Retenu sans débat » | 02 ne mentionne jamais `Duration` ; il écrit `t.timeout(ms)` (02, L1008). Aucun littéral `250.ms` n'est construit (`docs/public`). « Retenu sans débat » n'est pas un statut. | Attribuer à 09 seul, et marquer « proposé ». |
| G-16 | (a) | 328 (Q3) | « `await` n'accepte `async` que pour les coroutines **stockées** » ; `await async f(x) within d` | La forme `await async f(x)` n'est pas stockée. Q3 dit en même temps que `await f(x)` suffit. La règle ne se lit pas. | Définir `await async f(x)`, ou le retirer. |
| G-17 | (a) | 195 ; 336 ; 328 | R10 « `catch e => valeur` ; `catch e { … }` pour une sortie » ; Q11 « `catch e { … };` sur une valeur ignorée » ; Q3 « `catch e : E => …` » ; D13 (registre) « `catch` without a type » | Quatre grammaires de `catch`. Q3 est typé, R10 et D13 ne le sont pas, et Q11 donne au bloc un autre rôle que R10. Le `catch` typé est construit (`tour.md` L1498, cité par 02). | Une seule grammaire de `catch` ; dire si D13 est tenu ou révisé. |
| G-18 | (a) | 286 ↔ 290 | « Chaque ligne se livre seule » ↔ « 0 Éditions + codemod (R14) prérequis de tout le reste » | Contradiction dans le même document. | Dire que l'étape 0 est un prérequis des étapes 3 à 6 seulement. |
| G-19 | (b) | 275-278 | « `tour.md` L728-733 … **oui**, relu » ; `simd.md` L595 ; `structs-copy-and-own.md` L25-26 | Les trois corrections existent dans l'arbre de travail non commité : `tour.md` L728-738 documente l'exception des primitifs ; `simd.md` L595 est passé de `let mut` à `var` ; `structs-copy-and-own.md` L25-26 a été réécrit. Le texte cite HEAD sans le dire. HEAD confirme pourtant chacun des trois constats. | Nommer la révision lue (HEAD `578144a8b3`) et noter que ces trois points sont déjà corrigés dans l'arbre. |
| G-20 | (b) | 277 | « l'un dit que `as` **refuse** un flottant vers un entier, l'autre qu'il tronque et sature » | Aucun document ne dit que `as` refuse. `tour.md` L737 dit que `as` tronque et sature ; L747 dit que « any float into an integer need a spelling » ; `link_name_sqrt.axle` dit « the saturating `as` cast ». La tension réelle est entre « need a spelling » et le fait que `as` est une épellation. Ce n'est pas une contradiction telle quelle. | Reformuler la contradiction réelle. |
| G-21 | (b) | 282 | « `csv.axle` L4-9 : boucle `for (let i …)` … présentée comme inexistante » | `csv.axle` L5-8 présente cette boucle comme usage **valide** (vision 08, L313-314). Le défaut réel est `let` (non réassignable depuis D1 ; `var` est la forme), pas l'inexistence de la forme. | « présentée comme valide, alors que `let` n'est plus réassignable (D1) ». |
| G-22 | (b) | 355-357 | « Programmes de plus de 400 lignes » (les dix) | `scratchpads/08_outil_cli_projet/` est un dossier : `axle.toml` 17 lignes, `README.md` 34 lignes, `src/` et `tests/` vides. Ce n'est pas un programme. | « neuf programmes et un projet ». |
| G-23 | (e) | 99-101 | « décision de principe consignée en mémoire du projet, 2026-11-12 » | La source est une mémoire personnelle hors dépôt. Aucune occurrence du principe dans `.claude/` ni `docs/`. Un lecteur du dépôt ne peut pas la vérifier. | Citer une source du dépôt, ou retirer l'appui. |
| G-24 | (d) | 237 | « Le dépôt a déjà tranché ces points » (§3) | §3 ne liste pas D3, D4, D7 et D11, pourtant rouverts par R7, R8 et R10. | Ajouter une ligne par décision rouverte, avec son statut. |
| G-25 | (d) | 167 | R8 étiquetée « [nouveau] » (constructeur primaire) | D7 (L1222) décrit `class Point(pub x : i32, pub y : i32)`, statut « Open » (L1241). Ce n'est pas nouveau. | Étiqueter « [confirme] ». |
| G-26 | (b) | 331 (Q6) | « **Refusé** par un code dédié » | Déjà construit : E0722 (`concurrency-primitives.md` L246 ; `tasks-and-async.md` L368). La question est présentée comme ouverte. | « Déjà refusé par E0722 ; reste à nommer la règle ». |
| G-27 | (b) | 132 ; 143 ; 326 ; 330 | `TimeoutError` (R5, Q1, Q5) ; « Retenu : `within` » (L143) | Le nom construit est `TimeoutException` (`async.md` L282, L298 ; `concurrency-primitives.md` L49 ; `async-io.md` L439). La méthode construite est `.timeout(ms)` ; le registre (README, ligne « Concurrency model ») parle de `.within`. La synthèse ne cite ni l'un ni l'autre. | Nommer l'existant, puis dire ce que la proposition change. |
| G-28 | (c) / (d) | 329 (Q4) | « `async fn` suspend et ne parque pas une pile ; `parks` ne s'écrit que pour une fonction synchrone » ; « `main` hérite » | Le construit refuse un appel parkant depuis un corps `async` (E0767, `errors.md` L152 ; `async.md` L576). Q4 propose l'inférence et l'héritage par `main` sans dire que c'est un changement de règle. | Dire que E0767 reste un refus, et que l'héritage par `main` est nouveau. |
| G-29 | (c) | 151-152 | « Même clé pour `never` » | `never` est un type de retour, pas un effet. Le mettre dans la même clé que `parks` mélange trois axes. | Traiter `never` dans le type de retour. |
| G-30 | (c) | 42-44 (§1, item 7) | « Un contrat qui n'est écrit nulle part » : `parks`, `async fn f() : i32` rend `Future<i32>`, conformité structurelle | Trois axes sous un même constat : effet, enveloppe de retour, satisfaction de trait. | Trois constats distincts. |
| G-31 | (c) / (d) | 120-121 | « Nom retenu : `own struct` (réutilise le mot d'ownership déjà dans le langage) » | `own` est un contrat de paramètre et un geste au site d'appel (`surface-refusals-2026-11.md` L27 : « `own` stays as a parameter contract »). R4 l'étend à la nature copie/déplacement d'un type, sans le signaler. | Noter l'extension et son écart avec le registre. |
| G-32 | (c) | 347 (Q22) | « `(x as Trait).m()` : `as` pour un cast de trait » | R2 limite `as` au numérique (L62-72) ; Q22 l'étend au trait. | Préférer `is` (rétrécissement) ; retirer `as` des casts de trait. |
| G-33 | (d) | 189-194 ; 231-233 ; R14 | R14 : « Un code d'erreur par cause, avec un champ `fix` lisible par machine » (présenté comme à faire) | Partiellement construit : `SemanticError.data: SemanticErrorData` est un payload structuré, posé par `with_data` pour les fabriques qui ont un correctif (`docs/internal/errors/README.md` L67-80). La synthèse le présente comme nouveau et n'en dit rien. | Dire ce qui existe (le payload, `with_data`) et ce qui manque (un champ `fix` uniforme). |

---

## 3. COSMÉTIQUES

| # | Cat. | Ligne | Citation exacte (courte) | Pourquoi | Correction proposée |
|---|---|---|---|---|---|
| C-01 | (e) | 17 | « Quatre propositions d'experts rouvrent une décision close : §3. » | §3 (L242-248) liste **sept** refus. | « Sept ». |
| C-02 | (e) | 31-33 | « Six experts sur dix la citent comme le premier défaut » (E0794) | E0794 est cité par sept visions (01 à 06, 08). « premier défaut » n'est vérifié nulle part. | « Sept experts la citent ». |
| C-03 | (e) | 163 | « Cinq experts la jugent invisible » (conformité structurelle) | Cités par quatre visions (04, 05, 08, 10). | « Quatre ». |
| C-04 | (e) | 21-22 | « trois experts le signalent » | Seuls 01 et 03 nomment le chemin ; 01 sans l'avoir lu. | « deux experts ». |
| C-05 | (e) | 247 | « 15 occurrences pour 479 lignes » (06) | Les 479 lignes sont vérifiées (vision 06, L752 et L876). Le 15 ne l'est pas. | Marquer « non compté ». |
| C-06 | (e) | 19 ; 233 | « 2 300 samples » | Vision 04 (L148) : environ 2 300 fichiers sous `compile_pass` seul, plus les autres dossiers. L'ordre de grandeur est juste, la portée ne l'est pas. | Préciser « fichiers de `tests/samples/` ». |
| C-07 | (e) | 41 | « de six à vingt causes (174 fichiers …, 02) » | 174 est vérifié (02, L166). « six à vingt » n'est pas trouvé dans 02. | Citer la source du chiffre, ou le retirer. |
| C-08 | (a) | 244 | « Retirer `new` (aucun, mais 06/08 le re-justifient) » | La cellule dit « aucun » puis cite deux experts. | « Proposé par 06 et 08 ». |
| C-09 | (f) | 281 | « `tetris.axle` / `snake.axle` » | Fichiers inexistants. Les bons chemins sont `examples/tetris/src/model/game.axle` (L19-23) et `examples/snake/src/model/game.axle` (L18-22). Le fond (trait sans receveur) est exact. | Corriger les chemins. |
| C-10 | (f) | 189 | « le registre l'a déjà décidé (point 9 du v0.23) » | « point 9 » est correct (tableau §0 du v0.23), mais le numéro de décision est D12 (L1227 ; statut « Open » dans le tableau de statut). | Citer « D12 ». |
| C-11 | (g) | 265-266 | « `for (i, v of xs)` retenu » ; 01 « `for i, v of xs` » | 01 n'écrit pas de parenthèses (Top 10 #9). Léger écart d'attribution. | Citer la forme de 01, ou marquer la variante. |
| C-12 | (b) | 194 | « `=>` ne signifie plus que « produit ce résultat » (05) » | `=>` reste dans les bras de `match` (R9 ; Q10 « `null =>` ») et dans `catch` (R10). La formule est fausse, pas seulement imprécise. | « `=>` ne sert plus qu'à produire un bras de valeur ». |
| C-13 | (b) | R3, ligne 91 | « `@vectorize` devient `must \| may \| off` » | Construit : `@vectorize(disable)` (`axle_parser/src/statements/mod.rs` L208). `off` n'existe pas. | Garder `disable`, ou marquer le renommage. |
| C-14 | (b) | 189 (R10) | « `println` sans `Console::` » | `hello.md` L36 : `println` est dans le prélude, et `Console::println(...)` reste permis. Le retrait n'est pas une correction. | Marquer le retrait comme proposition. |
| C-15 | (b) | 231-233 (R14) | « `edition = "2027"` dans `axle.toml` ; `axle fix --edition` » | Aucune notion d'édition dans `docs/public` ni dans le CLI. Présenté comme acquis, alors que tout le paragraphe est une proposition. | Marquer « proposé ». |
| C-16 | (f) | 286-305 | Diagramme en boîtes | Les bords droits sont mal alignés. | Réaligner. |
| C-17 | (f) | 275 ; 278 | « `tour.md` L728-733 contre L778 » | Numéros de HEAD, non dits. Voir G-19. | Préciser la révision. |
| C-18 | (e) | 12 ; 16 | « Concurrence, erreurs et SIMD sont les moins couverts » | Non vérifié dans les visions. 07 dit avoir lu en entier trois pages (tour, error-handling, tasks-and-async). | Citer le décompte par expert. |

---

## 4. Ce qui est juste (vérifié, aucune correction)

- E0027 et la règle « `.` pour l'instance » (`tour.md` L729-734) : exactes à HEAD.
- `extends` présent dans `class Sprite extends Node : Renderable` (`tour.md` L125) ; E0033 construit.
- Refus du registre repris en §3 : `T?` (`T | null` reste), `exception` fusionnée dans `class`, suppression de `new`, `&T`, `mut x.m()` (D1-bis : « The receiver is never marked »), `let` avec écriture de handle (D1-bis, règle 1). Les citations sont exactes.
- `failure-transport.md` L105-107 exclut les effets dans les types de fonction (tableau des valeurs de première classe).
- `docs/internal/language.md` cite bien `north-star.md` : c'est le chemin de §0 qui est faux (B-1).

### Attributions vérifiées (point g)

| Attribution | Source | Verdict |
|---|---|---|
| `i32.trunc` (R1, 01) | 01, Top 10 #6 (L1348) | exacte |
| `with` (R7, 01) | 01, Top 10 #3 (L1346) | exacte |
| `within` (R5, 01 et 05) | 01, Top 10 #5 ; 05, Top 10 #3 | exacte |
| `move struct` (R4, 04) | 04, L200 et L210 | exacte |
| `owned struct` (R4, 05) | 05, Top 10 #1 | exacte |
| `own struct` (R4, 06) | 06, C1 (L265-286) | exacte |
| `unsafe fn` (R13, 10) ; `getUnchecked` (R13, 10) | 10, C5 et A4 | exactes |
| 282, 155, 41, 174 (R8, R14, 02) | 02, « Mesuré » | exactes |
| `__` dans la stdlib (R11, 09) | 09, §1.2 | exacte |
| tetris et snake sans receveur (04, 07) | 04, D11 ; 07, L114 | exacte (chemins faux, C-09) |
| « 13 pages sur 54 » (§0, 06 et 09) | 06, L878 ; 09, L16 | exacte |
| `Duration` (§4, 09 et 02) | 02 ne le mentionne pas | **fausse** (G-15) |
| « trois experts » pour north-star (§0) | 01 et 03 seulement | **fausse** (C-04) |
| « trois voix sur quatre » (R7) | §4 L266 : quatre contre un | **fausse** (G-10) |
| « cinq experts » (R7) ; « six experts » (§1) | 4 et 7 visions | **fausses** (C-02, C-03) |
| `await all` comme handle (R5) | suit 07 (L388), contraire au construit | **fausse dans le fond** (A-2) |

---

## 5. Comptes par catégorie

| Cat. | Bloquant | Gênant | Cosmétique | Total |
|---|---|---|---|---|
| (a) contradiction interne | 4 (A-1 à A-4) | 4 (G-14, G-16, G-17, G-18) | 1 (C-08) | 9 |
| (b) fait faux sur le dépôt | 2 (B-1, B-2) | 14 (G-2, G-4, G-5, G-6, G-7, G-9, G-13, G-15, G-19, G-20, G-21, G-22, G-26, G-27) | 4 (C-12, C-13, C-14, C-15) | 20 |
| (c) mélange de concepts | 2 (C-1, C-2) | 7 (G-1, G-8, G-28, G-29, G-30, G-31, G-32) | 0 | 9 |
| (d) contredit une décision sans le dire | 1 (D-1) | 5 (G-11, G-12, G-24, G-25, G-33) | 0 | 6 |
| (e) chiffre non sourcé ou faux | 0 | 3 (G-3, G-10, G-23) | 8 (C-01 à C-07, C-18) | 11 |
| (f) numérotation ou renvoi | 0 | 0 | 4 (C-09, C-10, C-16, C-17) | 4 |
| (g) attribution | 0 | 0 | 1 (C-11) | 1 |
| **Total** | **9** | **33** | **18** | **60** |

Note : une ligne qui touche deux catégories n'est comptée qu'une fois, dans sa catégorie principale.

---

## 6. Les points demandés, traités à part

- **Suspension dans la clause d'exceptions** (R6 L148, Q5 L330, Q4 L329) : C-1, C-2, G-28. `parks` est une propriété d'appel refusée par E0767, pas une exception. Correction : le sortir de `! E`.
- **Contrat ou indice dans R3** : G-6 (`@overflow` inexistant, et mode arithmétique), G-7 (`@target` « jamais refusée » faux), G-8 (`@wait` non classé).
- **`@overflow` classé « contrat »** : G-6.
- **Mode de démarrage et type de handle** : A-1 (appel nu), A-2 (`await all`), A-3 (`Thread` comme handle), G-16 (`await async`).
- **Visibilité et ré-export** : D-1 (défaut par type construit), A-4 (façade contre « pas de ré-export »).
- **Recommandations contredisant un refus ou une décision** : D-1, G-11 (D4), G-12 (D11), G-13 (`extern "C"`), G-25 (D7), G-31 (`own`), G-33 (payload construit), G-24 (§3 dit « déjà tranché »).
- **Chiffres** : G-3 (574), G-10, C-01 à C-07.
- **Numérotation** : B-2 (D8 → D11), G-9 (D2 → D3), C-10 (D12), G-19 (révision), C-09 (chemins).
- **Concepts de la demande** : l'utilisateur a signalé `parks` dans `! E, parks`. Ce n'est pas le seul mélange : C-1 et C-2 (suspension et exception), G-29 (`never`), G-30 (trois axes du §1 item 7), G-31 (`own` et copie), G-32 (`as` et cast de trait).

---

Notes de méthode : aucun fichier du dépôt modifié, aucune commande cargo ou git écrivant. Vérifications par `git grep` (fichiers suivis) et `git grep --no-index` (visions non suivies). Fichiers écrits dans le dossier scratch : ce rapport, et un extrait de `tour.md` à HEAD (`tour_head.md`).
