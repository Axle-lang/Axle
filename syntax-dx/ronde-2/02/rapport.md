# Avocat du diable : sémantique de copie d'Axle (camp A contre camp B)

> Périmètre : lecture seule du dépôt `/home/matteo/RustroverProjects/axle`. Aucune modification du dépôt, aucun `cargo`, aucun `git` d'écriture. Ce rapport et `comparatif.axle` sont les seuls fichiers écrits, dans `/tmp/claude-1000/s/765837966066/scratchpad/round2/02/`.
> Sources lues : `syntax-dx/SYNTHESE.md` (R4, §3, §7 bis), `.claude/audit/decisions/README.md`, `.claude/audit/decisions/2026-11-23-syntax-review-v0.23.md` (D1 et D1-bis), `docs/public/memory/structs-copy-and-own.md`, `docs/public/language/tour.md` (sections variables, structs, paramètres), les scratchpads 03, 06 et 10, `.claude/audit/decisions/surface-refusals-2026-11.md` (ligne 25), `.claude/roadmap/features.md` §484.
> Comptages : `grep` et `wc` en lecture seule sur `tests/samples`, et `wc -w` sur les lignes réécrites.

## 1. Verdict

**Le camp A gagne**, mais pas dans la forme recommandée par la SYNTHESE sans conditions. Le chiffre qui décide est la borne des sites touchés : **644** lignes `let/var x = y;` dans les samples (ce que B peut toucher au plus) contre **174** lignes de champ de type tableau (ce que A doit passer en `own struct` au plus). B touche environ 3,7 fois plus de sites. Le total de mots sur les six extraits est **à égalité (41 contre 41)**, donc le bruit ne tranche pas.

Le camp B garde deux avantages réels, que le verdict ne balaie pas : la ligne seule dit la vérité sur les déplacements, et l'erreur tombe sur la ligne du geste manquant. Il est le seul à donner une règle uniforme pour les génériques. Ce sont ces trois points qui imposent les conditions du §6.

## 2. Ce que j'ai écrit et comment je l'ai compté

Chaque extrait a été réécrit dans les deux camps. Les réécritures sont miennes, pas celles des scratchpads. Le compte est `wc -w` sur les lignes qui diffèrent entre les deux camps, pas sur les blocs entiers. Hypothèses A, à trancher et signalées dans le fichier :

- `copy` est refusé sur un `own struct` (la SYNTHESE ne le dit pas ; le tour le dit seulement pour les tableaux et les objets, `structs-copy-and-own.md` Limits).
- `Shared<T>` n'est pas « possédant » sous A : une copie d'un handle est un incrément, donc `Value` reste plate.
- `[...xs]` copie un tableau à l'intérieur d'un littéral (le tour l'écrit pour les tableaux).

Les scratchpads mélangent les deux camps : le 03 écrit `own struct Batch` (L59) et `copy batch` (L355) dans le même fichier ; le 06 écrit `own enum Value` (L731) et `copy found` (L760). Ce constat compte pour la lisibilité (§4) : les rédacteurs, qui sont des lecteurs du langage, n'ont pas tenu un seul camp.

## 3. Les six extraits

Tous les numéros de ligne renvoient aux scratchpads. Le détail (pourquoi, erreur, ligne seule) est dans `comparatif.axle`.

### X1 · 03 L57-63 et L320 : déclaration de `Batch` et littéral

| | Camp A | Camp B |
|---|---|---|
| Déclaration | `own struct Batch {` (4 mots) | `struct Batch {` (3 mots) |
| Littéral L320 | `rows: own rows` (identique) | identique |
| Erreur | à la déclaration, si on écrit `struct` avec un tableau : un seul site | à chaque `let` ou transfert de Batch sans geste |

Lecture : A dit la nature une fois. B ne la dit jamais, et c'est chaque geste qui la porte. La réserve 1 de la SYNTHESE (le littéral ramène `own`) vaut pour les deux camps : le champ reçoit une variable locale, il faut écrire le geste.

### X2 · 03 L342-362 : consommer le lot, ou le copier pour l'audit

| | Camp A | Camp B |
|---|---|---|
| `calibrated` | `var result = batch;` (4 mots), déplacement silencieux | `var result = own batch;` (5 mots) |
| `calibratedForAudit` | pas de `copy` : `var adjusted = Batch { source: batch.source, rows: [...batch.rows], filled: batch.filled };` (12 mots) | `var adjusted = copy batch;` (5 mots, inchangé) |
| Total | 16 mots | 10 mots |
| Erreur | sur une lecture de `batch` plus loin (E0501 tombe sur la lecture, pas sur le déplacement) ; `copy` refusé ligne 355 | sur la ligne 343 si `own` manque |

Lecture : c'est l'extrait qui frappe le plus. Sous A, `var result = batch;` se lit comme une copie et déplace, c'est exactement la réserve 2 de la SYNTHESE. Et **A n'a aucune écriture courte pour copier un type possédé** : la copie d'audit devient un littéral à la main. C'est le trou le plus solide de B.

### X3 · 03 L375-377 : lire un élément plat d'un tableau

| | Camp A | Camp B |
|---|---|---|
| Ligne | `let row = batch.rows[i];` (4 mots) | `let row = copy batch.rows[i];` (5 mots) |
| Erreur | aucune ; si `Measurement` reçoit un tableau, le refus tombe à sa déclaration | à chaque lecture d'élément de struct, à chaque site |

Lecture : `row` n'est jamais modifié. Le `copy` de B est un bruit systématique, et il contredit la clause de D1-bis « `let p = h.pos;` reste une lecture ». C'est le point le plus fort contre B, et c'est le même point que la SYNTHESE appelle « contredit D1-bis » (R4).

### X4 · 06 L731 et L757-761 : `Value` stockée dans un cadre, rendue par `lookup`

| | Camp A | Camp B |
|---|---|---|
| Déclaration | `enum Value {` (3 mots), plate | `enum Value {` (3 mots) |
| Arm | `found => found,` (3 mots) | `found => copy found,` (4 mots) |
| Erreur | aucune si `Value` est plate ; si elle était `own` (scratchpad), refus ici, sans écriture légale restante pour rendre une valeur d'une map | sans `copy`, refus à la ligne 760 |

Lecture : le scratchpad écrit `own enum Value` puis `copy found` : incohérent dans les deux camps. Sous A, la bonne forme est de laisser `Value` plate, ce qui suppose que `Shared<T>` ne soit pas possédant (hypothèse à trancher). Sous B, la copie s'écrit et il n'y a pas de nature à déclarer.

### X5 · 06 L651 : le nœud binaire reprend son fils gauche

| | Camp A | Camp B |
|---|---|---|
| Ligne | `left = Expr::Binary { operator, left, right, at };` (9 mots) | `left = Expr::Binary { operator, left: own left, right: own right, at };` (13 mots) |
| Erreur | aucune ici (`left` est réaffectée dans la même instruction) ; sinon E0501 au prochain lecteur, loin | sur la ligne du littéral si `own` manque |

Lecture : c'est le cas le plus honnête pour A. Il est plus court de quatre mots, et sûr parce que `left` est réaffectée. Mais la ligne seule se lit comme une copie, le transfert est invisible. C'est la réserve 2 à nouveau, sous une autre forme.

### X6 · 10 L781 : rendre une struct plate depuis un objet synchronisé

| | Camp A | Camp B |
|---|---|---|
| Ligne | `return self.cache.statistics;` (2 mots) | `return copy self.cache.statistics;` (3 mots, scratchpad) |
| Erreur | aucune (struct plate, copie silencieuse) | sans `copy`, refus à la ligne 781 |

Lecture : `CacheStatistics` ne contient que des entiers. Le `copy` est un bruit que personne ne lit. Sous A, un lint pourrait le signaler comme superflu.

### Bilan des six extraits

| Extrait | A (mots) | B (mots) | Où tombe l'erreur (A / B) |
|---|---|---|---|
| X1 Batch | 4 | 3 | déclaration / chaque transfert |
| X2 consommer / auditer | 16 | 10 | lecture plus loin (E0501) / ligne du geste |
| X3 lire un élément | 4 | 5 | aucune / chaque lecture |
| X4 Value | 6 | 7 | aucune (Value plate) / ligne 760 |
| X5 littéral récursif | 9 | 13 | aucune (réaffectée) / ligne du littéral |
| X6 statistiques | 2 | 3 | aucune / ligne 781 |
| **Total** | **41** | **41** | |

## 4. Tableau comparatif

| Critère | Camp A (`own struct`) | Camp B (copie écrite) | Gagnant |
|---|---|---|---|
| **Lisibilité d'une ligne seule, déplacements** | Ment : `var result = batch;` et `left = …left…` se lisent comme des copies (X2, X5) | Dit la vérité : `own batch`, `own left` (X2, X5) | **B** |
| **Lisibilité, lectures** | Vraie et silencieuse : `let row = …`, `return …` (X3, X4, X6) | Vraie mais bruyante : le `copy` ne sert à rien | **A** |
| **Bruit (mots, six extraits)** | 41 | 41 | égalité ; A paie des réécritures rares (X2 audit), B des gestes répétés sur les lectures courantes |
| **Génériques** | Dépend de `T` : le marqueur est requis pour `K = Batch` et refusé pour `K = string` (10 L757 : `self.cache.put(own key, own value, …)`) | Uniforme : le geste s'écrit partout, mais la règle du tour « un `string` ne prend pas de marqueur » change | **B**, de peu |
| **Migration des samples** | Au plus 174 déclarations de champ tableau (borne haute ; des classes entrent dans ce compte) plus les copies d'un type possédé | Au plus 644 lignes `let/var x = y;` (borne haute ; scalaires, strings et handles y entrent) | **A**, environ 3,7 fois moins de sites |
| **Cohérence avec D1-bis** | Tient : `let` ne modifie pas, donc copie silencieuse ; `var` modifié partiellement demande `copy` (règle 2) | Rompt « `let p = h.pos;` reste une lecture » (X3) ; tient la règle 2 | **A** |
| **Cohérence avec `own` au site d'appel** | Aligné sur la direction de §484 : une valeur possédée est déjà possédée, pas besoin de geste | Ajoute des `own` sur les `let` (X2, X5) : va contre la direction de §484 | **A** |
| **Diagnostic** | Une erreur par type, à la déclaration ; E0501 tombe loin du déplacement | Erreur à la ligne du geste manquant ; N sites | **B** pour la localisation, **A** pour le nombre |
| **Copie d'un type possédé** | Impossible (X2 audit : réécriture à la main) | `copy` écrit, rien à réécrire | **B** |
| **Mélange dans les scratchpads** | 03 et 06 ont mélangé (`own struct` ou `own enum` avec `copy`) | Pas de nature sur le type, donc pas de mélange possible | **B** |

## 5. Le plaidoyer du camp B, le plus dur possible

1. **La ligne seule dit la vérité sur l'ownership.** Sous A, le déplacement le plus fréquent (X2 `var result = batch;`) se lit comme une copie. Un lecteur qui ne connaît pas le type se trompe. B n'a pas ce défaut : chaque transfert porte son geste.
2. **A n'a pas de copie pour un type possédé.** X2 le montre : `copy batch` est refusé et la réécriture est un littéral à la main. Si l'auteur veut auditer un lot, A le force à reconstruire le type champ par champ. B écrit `copy` et s'arrête là.
3. **L'erreur de A tombe loin.** Une réaffectation oubliée ne se voit qu'à la prochaine lecture (E0501 à cette lecture, pas au déplacement). B refuse à la ligne du geste manquant (X2, X5, X6). Le diagnostic à deux lignes (§910) corrigerait cela, mais il n'existe pas encore.
4. **Les génériques.** Sous A, `LruCache<K, V>.put` reçoit `own key : K`. Le même texte ne compile pas pour `K = string` (le tour dit qu'un `string` ne prend pas de marqueur) et pour `K = Batch`. B a une règle uniforme. C'est le seul critère où B gagne sans réserve.
5. **Les rédacteurs ont mélangé les deux camps.** Les scratchpads 03 et 06 écrivent `own struct` ou `own enum` et `copy` dans le même fichier. Si les auteurs du langage ne tiennent pas une règle à deux concepts, le lecteur ne la tiendra pas non plus. B n'a qu'un concept : le geste.
6. **Le bruit est à égalité.** Sur les six extraits, A et B pèsent 41 mots chacun. Le gain de lisibilité de A sur les lectures est donc payé par B en bruit, mais A paie le même poids en réécritures et en lignes trompeuses. Le total ne donne pas à A un avantage.

Ce que B ne peut pas défendre : la migration (644 sites contre 174), et la clause de D1-bis sur `let`. Ces deux points pèsent plus lourd que les six points ci-dessus.

## 6. Verdict motivé et conditions

**Le camp A gagne, avec trois conditions qui répondent aux points 1 à 4 du plaidoyer.**

1. **Diagnostic à deux lignes.** L'E0501 désigne à la fois le déplacement et la lecture, comme le propose le §910 du registre. C'est ce qui corrige la ligne seule (X2 calibrated, X5 sans réaffectation). Sans lui, A n'est pas défendable sur la lisibilité.
2. **Une copie pour `own struct`.** Deux options. (a) `copy` refusé, avec un message qui renvoie à une méthode `clone()` écrite à la main : c'est cohérent avec le principe de `structs-copy-and-own.md` (« a class says how it is copied »). (b) `copy` autorisé quand la struct déclare `clone()`. Je recommande (a) : moins de règles, et la réécriture de X2 est un seul `clone()` par type. A ne doit pas partir sans une des deux, sinon X2 n'est pas écrivable proprement.
3. **Marqueur générique redondant accepté.** Un argument de type générique accepte le marqueur quel que soit `T` ; il est lu à l'instanciation, puisque Axle monomorphise. Le texte devient uniforme pour `string` et pour `Batch`, et la règle du tour « un `string` ne prend pas de marqueur » se réduit à « le marqueur n'a pas d'effet ». C'est la seule décision à prendre pour les génériques, et elle ne demande pas B.

**Camp C (hybride) : étudié, non recommandé en premier.** A plus « le déplacement s'écrit toujours » (`let x = own a;`, `own` au littéral) donne 46 mots au lieu de 41. Il règle la réserve 2, donc la ligne seule, mais il réintroduit un `own` sur les `let`, contre la direction de §484, et il coûte les 644 sites côté déplacements. Je le garde en repli si la condition 1 est refusée : il est alors le seul moyen de rendre les déplacements visibles sans diagnostic à deux lignes.

**Ce que ce verdict ne règle pas.** La réserve 1 (le littéral ramène `own`) reste écrite : le scratchpad 06 L651 la paie deux fois par ligne. A-ideal (`left` sans `own`) la supprime, mais c'est exactement la réserve 2 qui revient. Les deux ne se règlent pas ensemble sans le diagnostic de la condition 1.

## 7. Incohérences de `syntax-dx/SYNTHESE.md`

1. **R5 : « garde les deux types de handle » contre la table.** Le texte affirme que la proposition « garde les deux types de handle ; elle ne change que les verbes », et §7 point 3 dit « les types ne changent pas ». Pourtant la table R5 donne `thread f(a)` → `Future<T>`, et le texte dit que disparaissent `Thread::run` et `Thread::create`. Si `thread` rend un `Future<T>`, le type `Thread` disparaît comme handle. C'est un changement de type, pas seulement de verbe.
2. **« ~2 300 samples » contre 3 190 mesurés.** R2 et R14 dimensionnent la migration sur 2 300 samples. Le dépôt en compte 3 190 fichiers `.axle` sous `tests/samples` (lecture seule). L'écart de 39 % change l'ordre de grandeur de la migration que la SYNTHESE décrit.
3. **« `own x` au site d'appel est gardé (par le registre) » contre le registre lui-même.** La SYNTHESE (§3, table des propositions rouvertes) cite une décision settled. `surface-refusals-2026-11.md` ligne 25 dit « kept, not removed ». Mais la ligne du README des décisions dit « the `own x` marker at the call site is removed », et `roadmap/features.md` §484 dit « decided as removed ; it is still accepted by the parser ». Le registre se contredit. Cela change le calcul de R4 : si le marqueur d'appel disparaît, les 972 occurrences de `own` des samples changent dans les deux camps, et B perd son argument sur `own` d'appel. La SYNTHESE devrait signaler ce conflit au lieu de le trancher silencieusement.

Point à noter, hors des trois : R4 appelle `own struct` un mot « déjà dans le langage », alors que `own` est aujourd'hui un geste ou un contrat de paramètre, jamais une nature de type. La charte « un token, un sens » de la revue v0.23 (§4.2, `tour.md` n'en parle pas) déclare `own` « unchanged — already good » à trois positions. Ajouter une quatrième position de sens différent contredit la charte « un token, un sens » que la SYNTHESE ne traite pas.

## 8. Limites

- Le compte de mots porte sur mes réécritures, pas sur les scratchpads. Il est reproductible avec `wc -w` sur les lignes citées.
- Les bornes de samples (644, 174, 187, 972) sont des `grep`. Elles ne lisent pas les types : ce sont des bornes hautes, pas des devis. Je n'ai pas compté les structs qui deviendraient `own` sous A : il faudrait leur type réel.
- « Ligne seule lisible » est un jugement. Je l'ai fondé sur ce que la ligne dit du transfert, pas sur une mesure de lecture.
- Les hypothèses A (§2) sont à trancher avant toute décision. Si `copy` sur `own struct` est autorisé, X2 se réécrit en une ligne et le verdict se resserre en faveur de A.
- Aucun programme n'a été compilé : les scratchpads et le comparatif sont de la syntaxe cible.

## 9. Fichiers

- Rapport : `/tmp/claude-1000/s/765837966066/scratchpad/round2/02/rapport.md`
- Comparatif : `/tmp/claude-1000/s/765837966066/scratchpad/round2/02/comparatif.axle` (six extraits dans chaque camp, commentés pour le pourquoi)
