# Ronde 3, agent 01 : défendre `try expr` au site d'appel

Date : 2026-12-15. Périmètre : la forme `let raw = try readFile(p);` contre `let raw = readFile(p);`
(aujourd'hui, `!` dans la signature, aucune marque au site).

Méthode : lecture seule. Pas de cargo, pas de git. Les comptes sont des scripts Python de lecture
(regex et appariement de parenthèses, pas de parseur) sur `tests/samples/compile_pass` et sur
`crates/5-stdlib/axle_stdlib/axle`. Rien n'est compilé. Étiquettes : **[construit]** = vérifié dans
la doc ou un sample ; **[proposé]** = ce rapport ; **[hors dépôt]** = connaissance générale non vérifiée.

---

## 0. Ce qui est construit aujourd'hui

| Fait | Où |
|---|---|
| L'appel qui propage ne porte aucune marque : « the call site carries **no marker** » | `docs/public/errors/error-handling.md:326-338`, `docs/public/language/tour.md:1422` |
| Un appel faillible non couvert est refusé (E0005) | `error-handling.md:322-324` ; `tour.md:1425-1427` ; sample `tests/samples/compile_fail/exceptions/unhandled_checked_exception.axle` |
| Le `?` postfixe est refusé au parse, par nom | `error-handling.md:347-350` ; 7 samples `compile_fail/exceptions/question_*.axle` (EXPECT PARSE). Le ronde-2/08 en annonce 8 : je n'en trouve que 7. Le `?` refusé reste un `ERR_UNEXPECTED_POSTFIX` (`crates/1-frontend/axle_parser/src/messages.rs:202`) |
| Le `!` postfixe est réservé pour une future capture de résultat | `crates/1-frontend/axle_parser/src/messages.rs:203-207` |
| `catch` en forme valeur : `expr catch e { … }`, `expr catch e => v` | `error-handling.md:352-383` ; `tour.md:1421` |
| Le bloc `try { } catch e : T { }` couvre plusieurs appels | `error-handling.md:385-403` ; `tour.md:1423` (« A `try` covering several fallible calls ») |
| `new X(…)` qui échoue propage son ensemble comme un appel | `error-handling.md:565-586` |
| `throw` construit et lève, sans `new` | `error-handling.md:308-322` |
| `panicMsg` et les fautes implicites (`a[i]`, `/`) ne sont pas des exceptions | `error-handling.md:199-213` |
| `try` est un mot réservé du lexique | `crates/1-frontend/axle_lexer/src/keywords.rs:76`, `token.rs:145` |
| Dans les instructions, `try` est dispatché vers `parse_try` | `crates/1-frontend/axle_parser/src/statements/mod.rs:91` ; `statements/throw_try.rs:26` (`expect(Token::Try)`), `throw_try.rs:29` (branchement sur `(`) |
| `await` d'un `async fn` : le corps lève **à l'await**, pas à l'appel | sample `tests/samples/compile_fail/exceptions/async_call_returned_out_of_its_try.axle` (E0005, commentaire L2-5) |
| `t.timeout(ms)` lève `TimeoutException` ; `await t.timeout(ms)` est une erreur de type | `tour.md:1655-1658` |
| Une impl ne lève pas plus que son trait (E0029) | samples `impl_throws_beyond_trait_contract`, `impl_throws_beyond_stdlib_trait_contract` |

**Point clé, à lire avant tout le reste.** Le sample `tests/samples/compile_pass/exceptions/propagation_needs_no_marker.axle`
dit en commentaire (L2-5) que la propagation passe « whether or not the call is written with a
marker ». Le commentaire suppose donc une marque **facultative**, et le nom du sample défend
l'absence de marque. Introduire `try` obligatoire renverse ce contrat épinglé : c'est une rupture à
justifier (CONV-034), pas un simple ajout.

---

## 1. (a) Sémantique exacte proposée

### 1.1 Marque obligatoire, pas facultative [proposé]

Facultative, la forme donne deux graphies pour le même fait : `f()` et `try f()` coexistent, et le
lecteur ne sait plus si l'absence de `try` veut dire « infaillible » ou « pas écrit ». C'est la faute
que la synthèse condamne (principe « un concept, une graphie », `expert-03-vision.md` (b.3)). La
doctrine du dépôt pousse dans le même sens : « a claim nobody has to make is a claim nobody checks »
(`CLAUDE.md` §7).

Obligatoire, la règle se vérifie dans les deux sens, par la même passe que E0005 :

| Cas | Verdict proposé |
|---|---|
| Appel faillible sans marque, qui sort du cadre | erreur (E0005, texte réécrit, §6) |
| `try` sur un appel infaillible | erreur (nouveau, §6) : une marque qui ne dit rien n'est pas une marque |
| `try` sur un appel déjà rattrapé par `catch` sur place | erreur (nouveau, §6) : une seule marque par appel |
| `try` devant un `async` appelé sans `await` | erreur (nouveau, §6) : l'échec est levé à l'`await` |

Le troisième cas est le cœur de la proposition : **chaque appel faillible porte exactement une
marque, `try` ou `catch`**. Avec cette invariante, un lecteur trouve tous les points de faille par
`grep 'try\|catch'`, sans ouvrir une seule signature.

### 1.2 Option A ou option B, le vrai choix [proposé]

Le texte de la question suppose une seule règle. Il en existe deux, et elles ne donnent pas le même
nombre de sites.

- **Option A (recommandée)** : `try` marque **tout** appel faillible non rattrapé sur place, y compris
  à l'intérieur d'un bloc `try { }` qui le rattrape. Le `try` dit « cet appel peut échouer » ; le
  bloc englobant dit qui rattrape.
- **Option B** : `try` ne marque que les appels qui **sortent du cadre** (propagation). Un appel dans
  un `try { }` ne reçoit pas de marque, car le bloc le rattrape.

L'option B est moins de marques (§5), mais elle rend la règle non uniforme : `f();` à l'intérieur
d'un `try { }` ne dit pas s'il échoue, et le lecteur doit remonter le bloc pour le savoir. C'est
exactement le défaut que la forme prétend corriger. L'option A coûte plus de jetons et garde une
règle sans exception. Je retiens A.

### 1.3 Ce qui porte une marque, et ce qui n'en porte pas [proposé]

| Site | Marque |
|---|---|
| appel de fonction, méthode, méthode statique faillible (`Type::f`) | `try` |
| `new X(…)` avec constructeur `! E` | `try new X(…)` (`error-handling.md:567-569`) |
| `await h` quand la tâche de `h` peut lever | `try await h` |
| `h.timeout(ms)` | `try h.timeout(ms)` (`tour.md:1655-1657`) |
| appel dans `defer` ou `finally` qui sort du cadre | `defer try r.close();` |
| `super(…)` d'un constructeur faillible | `try super(…)` (à vérifier, cas `s08_super_ctor_throw_unhandled`) |
| `throw X(…)`, `throw e` | **aucune** : c'est l'origine de la faute, pas un appel qui la transporte |
| `c ?? d`, `o?.m`, `a[i]`, `x / y` | **aucune** : pas d'exception (`error-handling.md:199-213`) |
| appel à `T | null` ou `void` infaillible | **aucune** |

### 1.4 Liaison syntaxique [proposé]

`try` est un préfixe de l'expression. Il lie l'appel qu'il marque, et lui seul : `try a.b(c)` marque
`a.b(c)`, pas `a`. Pour un `await`, la marque va **avant** `await` : `try await h`, jamais
`await try h`, car l'échec est levé à l'`await` (sample `async_call_returned_out_of_its_try`).

Quand deux appels faillibles s'imbriquent, chacun porte sa marque (P1, `exemples.axle`). Une marque
unique sur l'expression entière ne dit pas lequel a échoué.

### 1.5 La marque suit le type déclaré du receveur [proposé]

Pour un appel par trait, la marque suit l'ensemble déclaré par le trait (`Handler.handle ! HttpFailure`,
`scratchpads/07` L654), pas celui de l'implémentation : une impl ne peut que lever moins (E0029).
Une valeur de type fonction `(A) => R` ne porte pas de `!` aujourd'hui (E0834 proposé dans
`ronde-2/08` §2.8), donc `try h(x)` sur une valeur de fonction est toujours une erreur « n'échoue
pas ».

---

## 2. (b) Interactions

| Construction | Aujourd'hui | Avec `try` (proposé) | Verdict |
|---|---|---|---|
| `expr catch e => v` | rattrape sur place | la marque **est** le `catch` ; `try` devant est une erreur | tient. Un seul marqueur par appel |
| `try { } catch e : T { }` | rattrape le bloc | les appels du bloc portent `try` (option A) | tient, coûte des marques (§5) |
| `try (r : T = init) { }` | ressource | aucune marque ajoutée : c'est une liaison, pas un appel | tient. Mais le même mot `try` (§3) |
| `finally` | sortie du `try` | un appel dans `finally` qui sort porte `try` (`finally_throws_unhandled`, E0005 aujourd'hui) | tient |
| `defer` | fermeture à la sortie du bloc (`error-handling.md:520`) | `defer try input.close();` : `close` est faillible dans la stdlib (`io/io.axle:393`, `:510`) | tient, mais la forme `defer try` est nouvelle |
| `await` | l'échec est levé à l'`await` | `try await h` : la marque va sur l'`await`, pas sur l'appel | **tient seulement avec cette règle** ; un `try` posé sur l'appel `h = f()` marque le vide et doit être refusé |
| `spawn f(x)` | pas d'échec à la création | aucune marque ; l'échec est à l'`await` du `Future` | tient |
| `.timeout(ms)` | lève `TimeoutException` | `try h.timeout(ms)` | tient |
| `new X(…)` faillible | propage | `try new X(…)` | tient, « new » reste signal d'allocation |
| `throw` | origine | aucune marque | tient |
| `??` et `?.` | absence, pas d'échec | `try f(x) ?? d` : la marque lie `f(x)` seul, `??` s'applique au résultat | tient si la liaison est dite (§1.4) ; à écrire dans la doc |
| appels imbriqués `f(g(x))` | deux sites, un seul `!` visible | une marque par appel : `f(try g(x))` ou `try f(try g(x))` | tient, mais verbeux (P1) |
| boucle | chaque tour est un site | marque à chaque itération (`while` et `for` idem) | tient (P2) |
| `match` scrutinee | site comme un autre | `match try reader.next() { … }` | tient (E4) |
| corps de `test` sans `!` | E0005 si non couvert | `try` n'aide pas : un test ne déclare pas de `!`. Le scratchpad 03 L559 appelle `parseLine` nu dans un `test` | **ne tient pas, cas ouvert** (§7) |
| valeur de type fonction | pas de `!` (E0834 proposé) | `try` infaisable | tient, sans rien ajouter |
| appel par trait faillible | `!` du trait | `try` suit le trait (§1.5) | tient |

---

## 3. (c) Collision de mot : trois sens pour `try`

Le lexique a déjà deux sens, et la forme en ajoute un troisième :

1. **instruction `try { } catch`** : bloc qui rattrape (`error-handling.md:385-403`) ;
2. **instruction `try (r : T = init) { }`** : ressource (`tour.md:1545-1561`) ;
3. **expression `try f(x)`** : marque d'un appel (proposé).

Le parseur le voit bien : `statements/mod.rs:91` envoie tout `try` initial vers `parse_try`, et
`throw_try.rs:26-29` branche sur `(` et `{`. Trois conséquences concrètes :

- **Au début d'instruction**, `try divide(a, b);` (propagation en instruction) n'est pas l'un des
  deux blocs. Il faut un nouveau chemin dans `parse_try`, qui décide : `{` → bloc ; `(` → ressource
  **ou** expression parenthésée, à trancher par regard avant sur `IDENT :` ou `IDENT =` ; sinon →
  expression. Le cas `try (readFile(p));` est ambigu sans ce regard.
- **En position de valeur**, `try` est un préfixe d'expression (`expressions/prefix.rs`). Pas de
  collision, mais la même lettre désigne deux niveaux : un bloc qui couvre plusieurs appels, et une
  marque sur un seul.
- **Le lecteur humain** : la doc publique dit déjà qu'un `try { }` est « a `try` covering several
  fallible calls » (`tour.md:1423`). Lire `let raw = try readFile(p);` comme « essaie de lire » est
  l'erreur naturelle, et elle n'est pas loin de la vérité : la marque signale un appel qui peut
  échouer. La confusion réelle est entre « rattrape » et « marque » : `try f()` ne rattrape rien,
  `try { f(); }` rattrape. Le mot est partagé par deux sémantiques qui ne se rattrapent pas.

Prior art hors dépôt [hors dépôt, non vérifié ici] : des langages voisins (Swift par exemple) exigent
un marqueur `try` au site d'un appel qui peut lever, et gardent un bloc `do`/`catch` séparé. La
forme est donc connue. Le coût de la collision est réel, mais il se traite par la grammaire, pas
par un autre mot.

---

## 4. (d) Ce que le compilateur y gagne

**Gagne** [proposé] :

1. **Une vérification dans les deux sens.** Le `try` est une assertion que sema contrôle contre le
   `!` de l'appelé. Si le `!` d'une fonction change, chaque site devient une erreur précise : le
   diagnostic désigne la ligne, pas la fonction.
2. **Une correction mécanique.** « Insérer `try ` devant l'appel » est une correction triviale. Elle
   rentre dans le champ `fix` proposé en ronde-2/08 §5.3. E0005 deviendrait corrigeable par machine,
   ce qu'il n'est pas aujourd'hui.
3. **Une liste des sites qui quittent le cadre.** Le LSP peut afficher les points de sortie d'une
   fonction sans analyser le corps (`inlay_hints.rs` existe).

**Ne gagne pas** :

- **Rien en codegen.** La marque est une entrée vérifiée par sema, pas un fait dérivé. Elle n'ajoute
  aucun `match &x.kind` ni aucun fait stampé à codegen (`CLAUDE.md` règle 1). La propagation reste
  celle du post-appel.
- **Pas de nouvelle analyse.** E0005 prouve déjà la couverture. `try` prouve la **localisation** :
  « ce site est celui qui quitte le cadre ». C'est un fait que la passe calcule déjà de façon
  implicite.

---

## 5. (e) Coût mesuré

Méthode (script Python de lecture, non compilé) :

1. Liste des fonctions et constructeurs déclarés avec `! E` dans `tests/samples/compile_pass`
   (2 320 fichiers) et dans `crates/5-stdlib/axle_stdlib/axle` (58 fichiers).
2. Pour chaque nom déclaré faillible, comptage des appels `nom(` (hors déclaration, hors `throw`,
   `super`, et `new` pour les constructeurs), puis classement du site : rattrapé par `catch` sur
   place, dans un bloc `try { }`, ou nu.
3. **Deux bornes**, parce que le nom seul ne dit pas le type. Borne basse : noms déclarés faillibles
   et jamais non faillibles ailleurs. Borne haute : tous les noms déclarés faillibles, y compris ceux
   qui sont aussi des méthodes non faillibles ailleurs.

Chiffres :

| Mesure | Valeur |
|---|---|
| fichiers `compile_pass` | 2 320 |
| déclarations `fn` dans les samples | 6 268, dont **602 avec `!`** (9,6 %) |
| constructeurs dans les samples | 1 338, dont **31 avec `!`** |
| déclarations `fn` stdlib | 1 139, dont **232 avec `!`** (cohérent avec `ronde-2/08` §1) |
| blocs `try { }` dans les samples | **467** |
| blocs ressource `try (…)` | 17 |
| lignes `catch` | ~500 (approximatif) |

**Sites d'appel faillible, samples :**

| Borne | Total | Rattrapés sur place | Dans un `try { }` | Nus (propagation ou hors `try`) |
|---|---|---|---|---|
| basse (noms non ambigus) | **1 121** | 26 | 307 | 788 |
| haute (noms des samples faillibles) | **1 949** | 38 | 383 | 1 528 |

Haute borne tous noms (samples et stdlib) : 3 961. Je ne la retiens pas : `get` est faillible dans
une déclaration et nullable dans `HashMap.get`, donc le compte est gonflé.

**Ce que coûte chaque option :**

| Option | Marques à écrire, samples | Lecture |
|---|---|---|
| A (recommandée) : tous les appels non rattrapés sur place | **1 095 à 1 911** | une règle, sans exception |
| B : seulement les appels qui sortent du cadre | **788 à 1 528** | règle non uniforme dans les blocs `try` |

Plus les sites **internes à la stdlib** (les 232 signatures faillibles et leurs appels), non comptés.

**Remarque sur l'argument du registre.** La synthèse et `ronde-2/08` §3.2 disent que le coût se réduit
au cas `removeAt`, que D13 supprime. Ce n'est pas vrai : `removeAt` est un cas isolé. Le coût réel
est l'ensemble des appels d'environnement (I/O, parse, réseau, délai), de l'ordre du millier de sites
dans les samples. Le registre a raison de dire que la forme ne se justifie pas par `removeAt` ; il
a tort de dire que son coût est marginal.

**Migration.** Elle peut être mécanique : le compilateur sait déjà quels sites sont faillibles
(E0005). Un codemod qui insère `try ` aux sites signalés réécrit les 1 000 à 1 900 marques sans
relecture à la main, sur le modèle de `axle fix --edition` proposé en `ronde-2/08` / SYNTHESE R14.
Les samples d'échec, eux, doivent être relus : un `EXPECT_ERROR: E0005` change de sens.

---

## 6. (f) Diagnostics nouveaux, avec leur texte [proposé]

Codes : E0823 à E0836 sont pris par le plan de `ronde-2/08` §5.2. Je réserve **E0837, E0838, E0839**
(à confirmer dans `error/code.rs`). Les textes suivent le ton des diagnostics existants (un fait, une
correction).

**E0837 : `try` sur un appel qui ne peut pas lever**
> `trim` ne peut pas lever d'exception : retire le `try` devant l'appel.

**E0838 : `try` et `catch` sur le même appel**
> `session.store.insert` est déjà rattrapé par `catch` sur cet appel : retire le `try`, il ne marque rien de plus.

**E0839 : `try` sur un appel asynchrone, l'échec se lève à l'`await`**
> `boom()` rend un `Future` : son échec est levé à `await`. Écris `try await boom()`, pas `try boom()`.

**E0005 (réécrit) : appel faillible sans marque**
> `readFile` peut lever `IOException`, que `load` ne déclare pas et ne rattrape pas : ajoute `try` devant l'appel pour propager, ou `catch e => …` pour rattraper ici.

Le texte de E0005 est volontairement plus long : il nomme l'exception et la deuxième solution. Le
champ `fix` (§4) porte la première, `Insert try `.

---

## 7. (g) Ce que la forme NE résout PAS

1. **Elle ne dit pas quelle exception.** `try readFile(p)` ne montre pas `IOException`. Le lecteur
   doit encore ouvrir la signature, ou l'indice LSP (`inlay_hints.rs`), qui ne coûte pas de jetons.
   C'est la réponse que l'expert 03 n'a pas retenue (R14 de la synthèse).
2. **Elle ne résout pas le cas `await`** : la marque doit aller à l'`await`, pas à l'appel, et deux
   règles à retenir (`try await h` vs `try h()`) restent un piège pour le lecteur comme pour
   l'auteur.
3. **Elle ne couvre pas les corps de `test`**, qui ne déclarent pas de `!` (scratchpad 03 L559).
   Cas ouvert, à trancher avant.
4. **Elle double le `!`.** Un changement de `!` fait bouger chaque site. C'est le défaut que
   `CLAUDE.md` §7 nomme « two doors for one boundary diverge ». Le contrôle dans les deux sens
   supprime la divergence, mais le churn reste : un changement de `!` coûte des éditions.
5. **Elle ne règle pas les noms ambigus de la stdlib** (`get` nullable ou faillible selon la classe),
   qui encombrent déjà la lecture indépendamment de `try`.
6. **Elle n'ajoute aucune garantie à l'exécution**, ni à la codegen. Le gain est dans la lecture et
   le diagnostic.
7. **Elle ne règle pas le contrat `propagation_needs_no_marker`** : le renverser est une rupture, et
   le sample doit être réécrit en même temps que la règle (CONV-034).
8. **Elle n'élimine pas le mot `try` partagé** : la grammaire le gère, la lecture humaine reste à
   apprendre (§3).

---

## 8. Exemples

Voir [`exemples.axle`](exemples.axle) : dix extraits réels E1 à E10 (03, 07, 08), deux cas
pathologiques P1 (imbrication) et P2 (boucle mêlant `try` et `catch`), et un refus. Chaque bloc donne l'avant et l'après en colonnes de commentaire.
Le fichier **ne compile pas**, la forme n'existe pas.

---

## 9. Verdict

- **Ne pas garder `try` obligatoire maintenant.** Le gain est réel (localisation, diagnostic, correction
  mécanique) mais il coûte 1 100 à 1 900 marques, une collision de mot, un renversement de sample
  épinglé, et ne dit pas l'exception.
- **Si la décision est rouverte, la forme défendable est** : `try` **obligatoire** sur chaque appel
  faillible non rattrapé sur place (option A), **refusé** sur un appel infaillible et sur un `catch` ;
  `try await h` pour les handles ; une marque par appel ; ensemble déclaré par le callee résolu.
- **Ce qui me ferait changer d'avis** : un relevé réel de la relecture (des fautes de localisation
  d'échec observées dans les PR), ou un prototype du check sema qui tourne sur les 2 320 samples
  sans faux positif hors les cas listés (§7.3 et §2 « test »).
- **Ce qui me ferait rester sur `!`** : un inlay LSP qui affiche l'ensemble de l'appel, livré et
  utilisé ; ou une mesure montrant que les fautes de localisation sont rares.
- **Position honnête sur le registre** : les décisions écrites (`surface-refusals-2026-11`) ne parlent
  pas de `try`. Le refus vient de `ronde-2/08` et de la synthèse, qui arbitrent contre
  `expert-03-vision.md`. Le registre `decisions/README.md` ne porte aucune décision de `try`. Il
  n'est donc pas « tranché » au sens du dépôt ; il est arbitré dans `syntax-dx/`.

## Incohérences relevées en passant

- `own x` à l'appel : `decisions/README.md` (ligne « removed », réglé en `§484`) et
  `surface-refusals-2026-11.md:25-28` (« kept, not removed ») ne disent pas la même chose. La
  synthèse §3 le signale. Ce conflit compte pour `try`, car il décide si le registre accepte une
  marque au site.
- Les 8 samples `question_*` annoncés par `ronde-2/08` §1 sont 7 dans `compile_fail/exceptions`.
- Le scratchpad 03 écrit `readLine` avec `string | null`. La stdlib le déclare `string ! IOException`
  (`crates/5-stdlib/axle_stdlib/axle/io/io.axle:879`). Les scratchpads ne sont pas alignés sur la stdlib.
