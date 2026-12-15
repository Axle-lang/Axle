# Verbes et handles : `spawn`, `async`, `thread`, `await`, `within`, `await all`, `detach`

Rapport round 2, angle 03 (verbes et handles, pas `parks`). Syntaxe cible, rien n'est compilé.
Compagnon : [`snippet.axle`](/tmp/claude-1000/s/765837966066/scratchpad/round2/03/snippet.axle) (table de vérité en code, cas refusés en commentaire).

## 0. Sources lues et limites

- Registre : `.claude/audit/decisions/README.md` L19 (« Concurrency model »: construit).
- Dépôt, docs : `docs/internal/concurrency/` (README, `join-all.md`, `handle-space.md` §« An abandoned task reads as consumed », `thread-world.md`, `async-world.md` en grep) ; `docs/public/concurrency/async.md` et `tasks-and-async.md` en entier ; `docs/public/language/tour.md` L1640-1670 et L1842 ; `docs/public/errors/errors.md` (E0719, E0721-E0726, E0767) ; `docs/internal/errors/codes/concurrency.md` ; `docs/internal/stdlib/concurrent.md`.
- Samples lus : compile_pass `async_fn_basic`, `await_all_basic`, `async_timeout`, `abandoned_task_result_is_released_once` (tête) ; compile_fail `async_main` (E0723), `async_no_suspension` (E0726), `await_all_twice` (E0510), `join_on_future` (E0719), `await_on_thread` (E0719), `abandoned_task_handle_borrowing_a_local_is_e0769` (E0769). Les autres noms de `tests/samples/compile_pass/concurrency/` (193) et `compile_fail/concurrency/` (82) ont été listés, pas ouverts un à un.
- SYNTHESE : R5, Q1 à Q3, §3, §7 relus. Scratchpads 02 et 07 lus par extraits (les lignes de concurrence), 03, 04 par grep.
- Comptages : grep brut, bruités. Ce ne sont que des ordres de grandeur.
- Rien n'a été compilé ni exécuté (consigne : pas de cargo, pas de git).

## 1. Ce qui est construit aujourd'hui

| Écriture | Aujourd'hui | Source |
|---|---|---|
| `spawn f(x)` | `Future<T>`. Démarre tout de suite sur un porteur, pile propre. Non attendue : abandonnée à la sortie de portée, résultat libéré. | `tasks-and-async.md` L87-112 ; `handle-space.md` « abandoned » |
| `f(x)`, `f` = `async fn` | `Future<T>`. Crée un cadre, ne lance rien. Le corps tourne à la première attente faite sur **ce** thread (n'importe laquelle). Non entraînée et non attendue : jamais exécutée, annulée à la sortie. | `async.md` L14-25 ; sample `async_fn_basic` (« Calling the async fn is lazy ») |
| `Thread::run(f, a…)` / `Thread::create` puis `run()` | `Thread` (sans valeur). `run` démarre ; `join()` attend et relance l'exception ; second `join` = `IllegalStateException` ; drop sans join = détaché. | `tasks-and-async.md` L276-352 |
| `await h` | `Future<T>` → `T`, consomme (E0510 à la seconde). Sur `Thread` : **E0719**. | `tour.md` L1842 ; `errors.md` L139 |
| `h.join()` | Sur `Thread` seulement. Sur `Future<T>` : **E0719**. | idem |
| `h.timeout(ms)` | Sur `Future<T>`. Expiration : coroutine annulée, tâche abandonnée, `TimeoutException`. Sur `Thread` : non fourni. | `async.md` L279-302 ; `tasks-and-async.md` L517-518 |
| `await all xs` / `Async::all(xs)` | `xs : Future<T>[]` (tableau homogène). Rend `T[]` dans l'ordre du tableau. `Async::all` mint un `Future<T[]>` stockable. Première exception **par index**, après que tous les enfants ont atteint un état final (pas de fail-fast). E0738 si non-tableau de Future, E0739 si arité. | `async.md` L108-139 ; `join-all.md` L250-262 |
| `h.isAlive()` | Peek non consommant, sur les deux handles. | `tasks-and-async.md` L290 |
| `detach` | **Absent** du lexer (`keywords.rs`). Le comportement « détaché » existe seulement implicitement : drop de handle. | grep `crates/1-frontend` |
| `within` | **Absent**. Aucun `.within(` dans docs ni samples. | grep |
| `thread` | **Absent** comme mot-clé (identifiant ordinaire). | grep lexer |
| `Duration` / `250.ms` | **Absents** de docs/public. Le délai est un entier en ms. | grep |
| `TimeoutException` | Présent : `lang.axle` L95 (`exception TimeoutException {}`). `TimeoutError` n'existe nulle part dans le dépôt. | grep |
| `Thread` vers `Future` | Non construit. Un corps de `Thread::run` n'a pas de valeur rendue (`SpawnResult::Discarded`). | `thread-world.md` L73, L98 |

Constats qui pèsent sur la conception :

- **Un appel async ne démarre rien.** C'est la doc (`async.md` L16-17) et le sample `async_fn_basic` (« Calling the async fn is lazy (mints a Future<i32>, runs nothing) »). Le mode `async` d'une forme proposée n'a donc **rien à retarder** : il ne fait que déclarer ce que l'appel fabrique.
- **Une coroutine n'a pas de driver tant que personne n'attend.** Une `detach async f()` ne tournerait jamais. C'est le point qui force la règle `detach` (§3, ligne 14).
- **`Future<T>` ne dit pas son backing.** Le handle est un type unique (décision « one handle type »). Un `detach h` sur un paramètre ne peut donc pas savoir si `h` est une coroutine. La règle de provenance (§3, ligne 15) en découle.
- **La règle de « un seul await »** (décision registre, construit) : `Future<T>` n'a que `await`. Le `join` appartient à `Thread` par décision.

## 2. Arbitrage R5 contre Q3 : appel nu d'une `async fn`

Contradiction : R5 écrit « appeler une `async fn` sans mode est refusé » ; Q3 écrit « `await f(x)` suffit ». Aujourd'hui l'appel nu est accepté partout (`let f : Future<i32> = fetch(41);` dans `async_fn_basic`).

**Décision proposée : une règle à quatre positions.**

1. `await f(x)` : accepté. L'`await` est le mode. Il n'y a rien à ajouter, comme Q3 le veut.
2. `async f(x)` : seule écriture pour **stocker, lier, passer, mettre dans un littéral, renvoyer**. Sans ce mode : **E0800**.
3. `spawn f(x)` avec `f` async : accepté (la tâche entraîne la coroutine sur sa boucle). Pas de `async`.
4. Un appel async nu en instruction (`f(x);`) : **E0800**. Aujourd'hui il ne fait rien, en silence.

Et `await async f(x)`, `async spawn f(x)`, `spawn async f(x)` : **E0801**, mode en double. Une seule graphie par intention (principe R1-R2 de SYNTHESE).

Raisons :
- La signature dit `: i32`. L'appel doit dire ce qu'il fabrique (objection 01 que R5 reprend).
- Accepter `await async f(x)` comme synonyme créerait deux graphies pour une intention.

Coût : `scratchpad 07` écrit `await async` **47 fois** (grep). Ce scratchpad est à réécrire. Le compteur d'appels nus est trop bruité pour être cité (grep brut ≈ 650 lignes candidates, dont beaucoup de faux positifs). Le vrai nombre demande `axle check` sur les samples, que je n'ai pas lancé.

## 3. Table de vérité

Légende : **[C]** construit, inchangé ; **[P]** proposé ; **[X]** refusé, avec le code.

| # | Forme | Démarre | Rend (type exact) | Expiration de `within` : qui est annulé | Exception : où elle sort | Statut |
|---|---|---|---|---|---|---|
| 1 | `spawn f(x)` | à l'appel, sur un porteur (un autre peut le prendre) | `Future<T>` | rien à annuler : la tâche **continue** jusqu'à sa fin, résultat libéré | au `await` ; si jamais attendue : jetée, jamais relancée | [C] |
| 2 | `async f(x)` | non : cadre alloué, corps tourne à la première attente faite sur ce thread | `Future<T>` | la **coroutine** : cadre libéré, corps jamais repris | au `await`, `within` ou `all` | [C] comme appel nu ; mode écrit [P] |
| 3 | `f(x)` nu, `f` async, hors `await` | (cf. 2) | (n'existe pas) | — | — | [X] **E0800** (construit : accepté) |
| 4 | `await f(x)`, `f` async | immédiatement, entraîne la coroutine | `T` | n/a (sans `within`) | relancée ici | [C] |
| 5 | `thread f(x)` | oui, immédiatement, thread OS | `Thread` (sans valeur) | le thread **continue** (rien à annuler) | relancée au `await` ; jetée si détaché | [P] sucre de `Thread::run` |
| 6 | `await h`, `h : Future<T>` | parke la tâche, ou entraîne la boucle en plan fixe | `T` (`void` si `void`) | n/a | relancée ici (E0005 si non gérée) | [C] |
| 7 | `await h`, `h : Thread` | comme 6 | `void` | n/a | relancée ici | [P] (E0719 retiré pour ce cas) |
| 8 | `await h within d`, `h : Future<T>` | comme 6, borné par `d` | `T` | **coroutine** annulée ; **tâche** abandonnée (continue) | `TimeoutException` à l'expiration ; sinon exception du corps | [P] ; construit : `h.timeout(ms)` |
| 9 | `await h within d`, `h : Thread` | comme 7, borné | `void` | thread **abandonné** (continue, `Thread` déjà détaché au drop) | `TimeoutException` ; sinon exception du corps | [P] nouvelle capacité ; construit : `.timeout` non fourni sur `Thread` |
| 10 | `await all hs`, `hs : Future<T>[]` | entraîne tous les enfants | `T[]` dans l'ordre du tableau ; `void` si `T` est `void` | n/a | première par **index** ; attente de **tous** les enfants avant de la lever | [C] ; retour `void` [P] (non vérifié) |
| 11 | `await all hs within d` | comme 10, borné | `T[]` | le join est annulé ; **enfants non collectés** annulés selon leur backing (coroutine annulée, tâche abandonnée) | `TimeoutException`, ou première par index | [P] ; construit : `Async::all(hs).timeout(ms)` |
| 12 | `Async::all(hs)` (mint) | non : cadre du join | `Future<T[]>` stockable | — | à l'attente du handle | [C] |
| 13 | `detach spawn f(x)` | immédiatement | rien (pas de handle) | — | jamais relancée ; le résultat est libéré | [P] ; construit : abandon silencieux |
| 14 | `detach thread f(x)` | immédiatement | rien | — | jamais relancée | [P] |
| 15 | `detach async f(x)` | — | — | — | — | [X] **E0803** : une coroutine sans attente ne tourne jamais |
| 16 | `detach h`, `h` variable | selon la provenance | rien | — | — | [P] accepté seulement si `h` est lancé par `spawn`/`thread` **dans la même fonction** ; sinon **E0803** (paramètre, champ) |
| 17 | handle lancé et **jamais réglé** sur une sortie normale (`spawn f(x);` nu, variable non lue sur un chemin) | — | — | — | — | [X] **E0802** [P] ; construit : silencieux (abandon ou jamais exécuté) |
| 18 | même chose sur une sortie **par exception** | — | — | — | — | [C] : abandon conservé, résultat perdu, pas de fuite de mémoire |
| 19 | `h.join()` (tout handle) | — | — | — | — | [X] **E0719** (message : utiliser `await`) |
| 20 | `h.timeout(ms)` | — | — | — | — | [X] **E0804** [P] ; construit : accepté |
| 21 | `await async f(x)`, `async spawn f(x)`, `spawn async f(x)` | — | — | — | — | [X] **E0801** [P] |
| 22 | `await spawn f(x)` | le porteur appelant reprend la tâche non démarrée | `T` | — | relancée ici | [C] |
| 23 | `await h` sur un handle déjà consommé | — | — | — | — | [C] **E0510** statique ; `IllegalStateException` à l'exécution si conditionnel |
| 24 | `await all hs` avec `hs : Thread[]` | — | — | — | — | [X] **E0738** (tableau de `Future<T>` seulement) |
| 25 | `await h` (ou `within`) dans une boucle d'une `async fn` | — | — | — | — | [C] **E0721** |
| 26 | `within d` avec `d` littéral ≤ 0 | — | — | — | — | [X] **E0805** [P] |
| 27 | `await all(hs)` (parenthèses) | — | — | — | — | [X] refusé : ambigu avec un appel à une fonction `all` ; forme retenue sans parenthèses |

Lecture rapide des colonnes « annulé » :

- **Coroutine** : seul backing qu'on peut arrêter. Son cadre est libéré, ses champs possédés aussi (`async_cancel_releases_owned_frame_field`).
- **Tâche (`spawn`)** : pile propre, elle tient peut-être un verrou : on la laisse finir, son résultat est libéré.
- **Thread OS** : même règle que la tâche.
- Un `await all … within` annule le join, et le join annule **ses** enfants non collectés (`join-all.md` L138). Les enfants suivent leur propre backing.

## 4. Grammaire EBNF informelle

```
attente    ::= 'await' opérande ( 'within' durée )? ( 'catch' clause )?
opérande   ::= 'all' expr_tableau                    (* Future<T>[] seulement, sans parenthèses *)
             | lancement                             (* await spawn f(x) : légal *)
             | appel_async_nu                        (* seulement f async, seulement ici *)
             | expr_handle                           (* variable, champ, retour *)

lancement  ::= 'spawn' appel                         (* f nommée, sync ou async *)
             | 'thread' appel                        (* [P] Thread *)
             | 'async' appel                         (* [P] Future, mode obligatoire pour stocker *)

detach     ::= 'detach' ( 'spawn' appel | 'thread' appel | identifiant )
join_all   ::= 'Async::all' '(' expr_tableau ')'     (* mint, [C] *)

appel      ::= nom_qualifié '(' args ')'             (* jamais une fermeture : E0734 / E0001 *)
durée      ::= entier_ms | duration_littérale        (* [P] duration_littérale absente *)

règle_mode : au plus un mode, immédiatement devant l'appel ; jamais deux.
règle_nu   : un appel async sans mode est légal seulement comme opérande direct d'un 'await'.
```

Règles de consommation :

- Un `Future<T>` ou un `Thread` est **réglé** par l'une de ces voies, sur chaque sortie normale : `await` (y compris `within`, `await all`), `detach` (à la provenance), ou transfert (`return`, argument `own`, stockage dans une collection dont la règle est donnée plus bas).
- Une sortie par **exception** ne demande rien : le handle est abandonné (comportement construit).
- Un handle est consommé **une fois** (E0510 statique ; à l'exécution en cas de conditionnel).

## 5. Cas limites

1. **Coroutine jamais entraînée, puis annulée** : aucun effet de bord du corps. Un `async f()` dont le résultat part à l'annulation ne fait rien. C'est le point à documenter en gras, car c'est le piège le plus silencieux.
2. **Coroutine qui attend un enfant `spawn`, puis annulée** : le cadre libère le handle de l'enfant. L'enfant est abandonné (il continue, son résultat est libéré). Sortie propre, pas de fuite de mémoire, mais un effet de bord de l'enfant peut survivre à l'annulation parente. C'est le comportement construit (`handle-space.md`, « abandoned »).
3. **`await all` avec un enfant lent après une erreur** : l'erreur est connue tôt, mais la levée attend le plus lent. Seul `within` borne l'attente. Fail-fast est **impossible** tant qu'un `spawn` ne peut pas être arrêté de l'extérieur.
4. **Handle transmis à un autre thread** : statiquement **E0729** (non portable) ; à l'exécution `IllegalStateException` (`join-all`, `handle-space`).
5. **Deux `await` sur des handles différents** : pas de problème. Une coroutine `async` démarre au premier `await` de **n'importe quel** handle du thread : `let a = async f(); let b = async g(); await a;` entraîne `b` aussi. C'est la concurrence voulue, mais elle explique pourquoi `detach async` serait muet.
6. **`within 0` ou négatif** : refus statique si littéral (**E0805**). Sinon, `TimeoutException` immédiate si la valeur n'est pas prête : un poll.
7. **`within` dans une fonction plain** : la boucle est entraînée en ligne, pas de parking. Dans une `async fn`, `within` parke la coroutine et arme un timer sur la boucle.
8. **Thread détaché et exception** : l'exception est jetée, personne ne la relance. C'est le même choix que `detach spawn`. Option à discuter : signaler sur la sortie d'erreur (non proposé ici).
9. **Collection de handles** (`workers.add(spawn f())`, scratchpad 02) : le handle est **transféré** à la collection. Il est réglé si la collection est drainée par `await all coll` sur chaque sortie normale, ou si la collection est elle-même renvoyée ou passée à `own`. **v1 proposée** : une boucle qui attend chaque élément n'est pas une preuve, et elle est refusée en **E0802** avec pour correctif `await all`. Réouvrable.
10. **Handle renvoyé** : le type de retour doit être `Future<T>` ; l'appelant règle. **Handle passé en paramètre** : la fonction qui le reçoit doit le régler (`await`, `detach` impossible sur un paramètre, ou transfert). Même règle, même E0802.
11. **`Future<void>` et `await all`** : `await all hs` sur `Future<void>[]` rend `void` (proposé). Aucun sample ne le couvre aujourd'hui.
12. **Tableau hétérogène** : `Future<i32>` et `Future<string>` ne vont pas dans un même tableau. Deux `await` séparés suffisent : les deux handles sont déjà lancés, donc ils tournent ensemble.

## 6. Diagnostics

### Codes existants, réutilisés

| Code | Sens | Changement proposé |
|---|---|---|
| E0005 | exception non gérée | inchangé |
| E0510 | second consommé | s'étend à `Thread` et à `await all … within` |
| E0719 | mauvais verbe | ne couvre plus que `.join()` (tout handle) ; `await` sur `Thread` devient légal |
| E0721-E0723, E0726 | structure `async` | inchangé ; `within` est compté comme `await` |
| E0728 | `await` d'un non-`Future` | inchangé (ex. `await h within d` puis `await` du résultat) |
| E0729 | non portable | inchangé |
| E0734 | fermeture passée à `spawn` | inchangé |
| E0738, E0739 | `await all` | inchangé ; `Thread[]` tombe sous E0738 |
| E0767, E0769 | parke / handle lié à un local libéré | inchangé |
| E0509 | emprunt passé à un lancement | inchangé |

### Codes nouveaux

Plage libre vérifiée : E0770 et E0772-E0799 sont utilisés, **E0771 est libre** mais non assigné. Les nouveaux codes vont de **E0800** à **E0805** (aucun trouvé dans le dépôt, `docs/`, `crates/`, `tests/`, `.claude/audit/`).

| Code | Déclencheur | Message proposé (anglais, comme le dépôt) | Correctif |
|---|---|---|---|
| E0800 | appel `async` nu, stocké, passé, littéral, renvoyé, ou en instruction | `` `{name}` is an `async fn`: write `async {name}(…)` to hold its future, or `await {name}(…)` to run it now `` | insérer `async` ou `await` |
| E0801 | mode écrit deux fois ou sur une forme qui n'en accepte pas | `` the mode is written twice in `{form}`: keep one, before the call `` | supprimer le mode redondant |
| E0802 | handle non réglé sur une sortie normale | `` `{name}` is a `Future<T>` that a path out of this scope leaves unawaited: `await` it, `detach` it, or hand it on `` | `await` ou `detach` à la provenance |
| E0803 | `detach` d'une coroutine, ou d'un handle de provenance inconnue | `` `detach` needs a handle that runs without a waiter: `spawn` or `thread`, not a coroutine `` | `detach spawn …` |
| E0804 | `.timeout(ms)` | `` `.timeout` is replaced by `await … within d` `` | réécriture mécanique |
| E0805 | `within` littéral ≤ 0 | `` a `within` duration must be positive, found {value} `` | corriger la valeur |

Règles de la doc d'erreurs (`axle-docs-errors`) : chaque code a son sample `compile_fail`, son entrée de catalogue (`docs/internal/errors/codes/concurrency.md`), son entrée publique si l'utilisateur le voit (`docs/public/errors/errors.md`). Un sample par code, rouge sans le correctif.

## 7. Ce qui change par rapport à l'existant, et le coût

| # | Changement | Existant | Coût | Risque |
|---|---|---|---|---|
| 1 | `await` sur `Thread` ; `.join()` retiré | 112 `.join()` dans les samples (grep) ; E0719 dans les deux sens | mécanique (codemod) ; `join_on_future` et `await_on_thread` changent de sens | faible |
| 2 | Appel async nu refusé hors `await` | accepté partout | **élevé** : `async_fn_basic` lui-même (`let f = fetch(41)`) devient E0800 ; scratchpad 07 (47 `await async`) à réécrire | moyen |
| 3 | `thread f(x)` sucre de `Thread::run` | `Thread::run` dans 52 fichiers | faible (sucre) | faible |
| 4 | `await h within d` remplace `.timeout(ms)` | 70 `.timeout(` | mécanique ; **dépend de `Duration`**, absent : sinon l'unité reste l'entier en ms | moyen |
| 5 | `within` sur `Thread` | refusé (`.timeout` non fourni) | faible côté runtime (abandon, comme `spawn`) | faible |
| 6 | `detach` (mot-clé) | absent ; 1 identifiant `detach` dans les samples (grep) | faible | faible |
| 7 | `thread` (mot-clé) | absent ; 2 identifiants `thread` dans les samples (grep) | faible, mais un mot réservé de plus | faible |
| 8 | E0802 : handle non réglé = erreur | silencieux ; `CancelFutureHandle` ne couvre que « tous les chemins » ; un chemin partiel fuit le résultat | **moyen-élevé** : un fait par sortie et par collection, dans `handle_flow`. L'infrastructure existe. `abandoned_task_result_is_released_once.axle` laisse le handle non lu **exprès** : il devra écrire `detach spawn` (la sémantique reste la même, le sample garde sa valeur de test) | moyen |
| 9 | Thread non réglé = E0802 (uniformité) | drop = détachement silencieux, documenté | faible à moyen ; `Thread::run` dans 52 fichiers à vérifier | faible |
| 10 | `thread f(x) : Future<T>` (R5, scratchpads 02, 04, 07) | **non construit** : un thread OS n'a aucun chemin de retour de valeur vers le propriétaire de la ligne de handle | **élevé** : boîte de résultat du thread vers le porteur propriétaire, portable, à concevoir | élevé. **Non recommandé maintenant** |
| 11 | `await all(hs)` avec parenthèses | sans parenthèses | faible | ambiguïté avec un appel |
| 12 | Garder `Async::all` | construit, documenté | aucun | aucun |
| 13 | `detach async` refusé | n/a | faible | aucun |

## 8. Décisions proposées (Q1, Q2, Q3, et les deux handles)

### Q1 : `await all` et `within`

- `await all hs` rend `T[]` dans l'ordre du tableau. Pour `Future<void>[]`, il rend `void` (proposé, non vérifié).
- Erreur : la **première par index** parmi les échecs, **après** que tous les enfants ont réglé. Pas de fail-fast (il faudrait arrêter un `spawn`, impossible).
- `await all hs within d` : `within` couvre le join entier. À l'expiration : le join est annulé, ses enfants non collectés suivent leur backing. La levée est `TimeoutException`.
- Forme : `await all hs within d` sans parenthèses, comme la forme construite.
- **Accord avec Q1 de SYNTHESE, avec deux corrections** : le nom est `TimeoutException` (dépôt), et la coroutine n'est pas la seule annulée : les enfants non collectés le sont aussi.

### Q2 : handle rangé dans une collection, ou renvoyé

- Oui, un handle est « attendu » si chaque sortie normale le règle : `await`, `await all` sur la collection, `detach` à la provenance, ou transfert (`return`, `own`).
- Une collection de handles n'est réglée que par `await all coll` ou transfert de la collection. Une boucle `for` qui attend chaque élément est refusée en v1 (E0802, correctif `await all`).
- Un handle renvoyé est réglé par l'appelant. Un handle reçu en paramètre est réglé par la fonction qui le reçoit.
- **Cela corrige Q2 de SYNTHESE** : la réponse « seulement si consommé ou transféré » est juste, mais `detach` doit être à la provenance, et une boucle n'est pas une preuve en v1.

### Q3 : appel nu d'une `async fn` (arbitrage R5 contre Q3)

- `await f(x)` : accepté (Q3).
- `async f(x)` : seule forme pour stocker, lier, passer, littéral, renvoyer (R5).
- Appel nu hors `await` : E0800.
- `await async f(x)` : E0801.
- Motif : une graphie par intention ; la signature dit `: i32`, l'appel dit ce qu'il fabrique.

### Les deux handles et le verbe

- **Oui** : les deux handles gardent leur type (`Future<T>` pour une valeur, `Thread` sans valeur). Seul le verbe s'unifie : `await`.
- `await t` sur `Thread` rend `void` et relance l'exception du corps. `.join()` disparaît (E0719 retargeté).
- `thread f(x)` rend `Thread`, pas `Future<T>`. Un thread qui rend une valeur n'est pas construit, et ne l'est pas dans cette proposition.
- Le verbe unifié rend la règle « une seule façon d'attendre » vraie sans toucher la représentation.

## 9. Incohérences de `syntax-dx/SYNTHESE.md`

1. **`thread` rend `Future<T>`, mais les deux handles gardent leur type.** R5 (table) écrit `thread f(a)` → `Future<T>` ; le même R5 dit « ma proposition garde les deux types de handle ». Le registre (décision « Concurrency model ») construit `Thread` comme second handle. Les scratchpads 02 (L450 : `Future<void>`), 04 et 07 (L1153 : `Future<i64>`) suivent la table, pas le principe. **Corrigé ici** : `thread` rend `Thread`.
2. **R5 contre Q3 contre les scratchpads.** R5 : « appeler une `async fn` sans mode est refusé » ; Q3 : « `await f(x)` suffit » ; scratchpad 07 : `await async f(…)` écrit 47 fois, forme que R5 ne prévoit pas. Les trois ne tiennent pas ensemble sans règle. **Arbitré** (§2).
3. **`within` réintroduit une décision close, sans la signaler.** `.claude/audit/decisions/README.md` L19 : le spec d'origine proposait `.within` pour le délai ; le langage a décidé le contraire (`.timeout`). SYNTHESE §3 liste les propositions rejetées par le registre, mais ne cite pas `within`. R5 le réintroduit. Même souci pour `TimeoutError` (absent du dépôt : le nom construit est `TimeoutException`, `lang.axle` L95) et `Duration` / `250.ms` (absents). **À trancher explicitement** avant tout codage.

Incohérences secondaires, à noter sans les traiter ici :

4. R5 et sa ligne `await all(hs)` : « un handle stockable » alors que `await` consomme (Q1 dit `T[]`). La forme stockable est `Async::all`, que R5 annonce comme disparu. Deux formes mélangées dans une ligne.
5. `detach h` (R5) : « refuse d'attendre, assume » n'envisage pas la coroutine, qui ne tourne jamais sans attente. Le scratchpad 07 écrit `detach async self.refuse(...)` (L683, L1022). Forme à refuser en E0803.

## 10. Points non vérifiés

- Rien n'est compilé. Les comportements « construits » viennent de la doc et de quelques samples lus, pas d'une exécution.
- Le comportement « chemin partiel fuit le résultat » vient de `handle-space.md` (« a handle another path abandons leaks rather than frees twice »), non reproduit.
- `await all` sur `Future<void>[]` : aucun sample.
- Le drop de `Thread` = détachement : documenté (`concurrency-primitives.md`, `tasks-and-async.md` L339), non testé.
- Les comptages (`.join()` 112, `Thread::run` 52, `await async` 47, appels nus ~650) sont grep brut. Le chiffre exact des samples touchés par E0800 et E0802 demande `axle check` sur `tests/samples/`.
- Le retour `void` de `await all` et la règle de collection (Q2) sont des propositions, pas des faits.
- `within` sur `Thread` est une capacité nouvelle : son coût runtime est estimé (abandon comme `spawn`), non mesuré.

## 11. Fichiers

- Rapport : `/tmp/claude-1000/s/765837966066/scratchpad/round2/03/rapport.md`
- Syntaxe cible : `/tmp/claude-1000/s/765837966066/scratchpad/round2/03/snippet.axle`
