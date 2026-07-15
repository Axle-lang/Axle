# Élision du bounds-check de store par invariant relationnel `cap == length(data)`

> **Statut** : idée / cadrage théorique. Pas implémenté. Follow-up @architect.
> **Origine** : audit perf de `tests/bench/collections/arraylist_intensive`.
> **ROI** : ~3-5% (les ajouts ne sont pas le goulot ; les lectures, déjà réglées
> par la non-négativité, l'étaient). À ne lancer que si on veut la voie
> compilateur-pure pour le principe, pas pour le gain brut.

---

## 0. Le problème, en une ligne

Le store `self.data[self.len] = value` de `ArrayList.add` est reborné à
l'exécution (`icmp ult self.len, length(self.data)` → `axle_panic_oob`), alors
que la garde de croissance juste au-dessus (`if (self.len >= self.cap) grow`)
prouve déjà `self.len < self.cap`. Il manque **un seul chaînon** :

```
self.len < self.cap            (prouvé par la garde)
self.cap <= length(self.data)  (← manquant : relation entre DEUX champs)
⟹ self.len < length(self.data) ⟹ store sûr, check élidable
```

`self.cap <= length(self.data)` est une **relation entre deux champs**, pas une
propriété d'une valeur isolée. C'est ce qui rend le problème structurellement
différent (et plus dur) que l'élision des lectures.

---

## 1. Non-relationnel vs relationnel (la distinction fondatrice)

- **Analyse non-relationnelle** (ex. le levier de non-négativité déjà livré,
  `hir_analyses/range`) : borne **chaque valeur indépendamment** — `x ∈ [0, N)`,
  `y ∈ [0, +∞)`. Le domaine des **intervalles** ne peut **pas** exprimer « x et
  y sont égaux » : il connaît chaque borne séparément, jamais leur lien.
- **Analyse relationnelle** : suit des faits **entre variables/champs** —
  `x == y`, `x ≤ y`, `Σ aᵢ·xᵢ ≤ c`. **Seul** un domaine relationnel peut porter
  `length(data) == cap`.

Un domaine d'intervalles est donc **incapable par construction** de résoudre ce
cas. C'est pourquoi l'extension qu'on a faite pour les lectures ne s'applique
pas ici.

---

## 2. Les domaines relationnels (du moins cher au plus puissant)

| Domaine | Exprime | Coût **compile-time** |
|---|---|---|
| Égalités (Herbrand / congruences) | `x == y` | quasi-linéaire — faible |
| Zones / DBM (difference-bound matrices) | `x − y ≤ c` | O(n²) mémoire, O(n³) clôture (Floyd–Warshall) **par point** — moyen |
| Polyèdres (Cousot–Halbwachs) | `Σ aᵢ·xᵢ ≤ c` | exponentiel pire cas — élevé |

Pour `length(data) == cap`, **une simple égalité suffit** (la ligne la moins
chère). Pas de polyèdres. Le coût compile-time serait **modeste**.

---

## 3. Deux coûts à ne jamais confondre

La colonne « Coût » ci-dessus = coût **à la compilation** (l'analyse tourne
*dans le compilateur*), **pas** à l'exécution.

- **Runtime (le binaire)** : **gain pur, zéro coût.** Une analyse statique a
  fini avant que le programme tourne ; le binaire fait *moins* d'instructions
  (un check en moins). Ici le gain est réel mais **petit** (~3-5%) car le check
  est un `load !invariant` hissé + `icmp` + branche jamais prise, bien prédite.
- **Compile-time (`axle build`)** : coût **réel** (temps CPU + mémoire pendant
  la compilation + maintenance). C'est ce coût qui fait que les vrais compilos
  **évitent** les polyèdres. Pour notre cas (égalités), il reste faible.

Réponse directe aux deux questions posées : « aucun coût ? » → au runtime oui, à
la compilation non. « un gain de perf ? » → au runtime oui, mais petit ici.

---

## 4. « Si c'est infaillible, l'implémenter c'est peanuts » — SOPHISME

Point central, contre-intuitif :

> **« Infaillible » (sound) n'est pas une hypothèse gratuite qu'on pose — c'est
> le théorème qu'on doit *prouver* pour chaque cas. Et cette preuve EST le
> travail.**

Une analyse sound ne l'est pas parce qu'on l'a décrété : elle l'est parce qu'à
chaque situation elle **refuse de conclure** quand elle n'a pas la preuve.
Écrire ces refus corrects, exhaustivement, c'est ça le boulot.

Corollaire qui inverse l'intuition : **chaque cas de plus (alias, shared,
threads) AJOUTE des obligations de preuve → c'est *plus* dur, pas "peanuts".**
Plus tu couvres de cas de façon sound, plus il y a de règles d'invalidation à
écrire correctement, et **un seul trou = corruption mémoire silencieuse** (une
élision de bounds-check fausse lit/écrit hors du buffer, sans diagnostic — le
pire bug possible dans un compilo).

---

## 5. Comment on établirait l'invariant (preuve inductive de classe)

L'invariant `length(data) == cap` est un **invariant de classe** : il doit tenir
à l'entrée/sortie de **chaque** méthode. Preuve par induction sur les écritures
des champs `data`/`cap` :

- **Appariement** : repérer la paire (buffer, capacité) — `data : T[]` n'est
  jamais écrit que par `malloc<T>(e)`, et `cap` reçoit le **même** `e` au même
  point.
- **Base** : le constructeur (`data = malloc<T>(INITIAL); cap = INITIAL`)
  **établit** la relation.
- **Pas d'induction (préservation)** : toute méthode qui écrit `data` ou `cap`
  doit ré-établir la relation. `__growTo` (`data = malloc<T>(newCap); cap =
  newCap`) → préservé. Toute méthode qui ne touche **pas** `data`/`cap` (le store
  d'`add`, `get`, `set`) le préserve trivialement.

Si **toutes** les écritures des deux champs respectent le motif
« `data = malloc<T>(e)` couplé à `cap = e` », l'invariant tient globalement.
C'est une vérification syntaxique/dataflow par classe.

Puis, au site du store `self.data[idx]` : si (a) `idx < cap` (narrowing sur la
garde de champ) **et** (b) l'invariant de classe tient **et** (c) aucune
écriture aliasée n'a pu intervenir entre la garde et le store → stamper
`check: Elided` sur le `HirLValue::Index`. Codegen lit le champ et émet le GEP
nu (CONV-001 : sema décide, codegen transcrit).

---

## 6. LES 3 CAS DURS (le cœur de la difficulté)

L'invariant `self.cap ≤ length(self.data)` doit tenir **au moment exact du
store**. Trois familles de choses peuvent le casser — chacune ajoute une
obligation de preuve.

### 6.1 Aliasing

Deux références `ArrayList` vers le **même** objet. Une écriture via l'une (un
`add` qui réalloue `data` et bump `cap`) invalide l'hypothèse locale de l'autre.

- **Obligation** : entre la garde `self.len < self.cap` et le store, prouver
  qu'**aucune écriture via un alias** de `self` ne réalloue `self.data` ni ne
  réduit `self.cap`.
- **État actuel** : l'analyse de bornes **refuse** les places `Field` pour
  exactement cette raison — commentaire de `LenKey`
  (`hir_builder/bounds/scope.rs`) : *« a Field receiver yields None … because
  proving its length loop-invariant needs alias reasoning this pass does not
  attempt »*. Suivre `length(Field)` demande de savoir quels écritures/appels
  tuent le fait.
- **Cas `add` précis** : entre le grow et le store il n'y a **aucun appel** →
  aucun canal d'alias → trivialement sûr. Le difficile, c'est le **cas
  général**.

### 6.2 Shared&lt;T&gt;

Un `Shared<ArrayList>` muté par **plusieurs propriétaires** (le partage est le
but même du tier Shared).

- **Obligation** : c'est le problème d'alias 6.1 **élargi** — plusieurs handles
  vivants sur le même buffer, plus le refcount. Toute mutation via n'importe
  quel handle vivant peut réallouer.
- **Difficulté** : un `Shared` circule (arguments, retours, champs) ; prouver
  qu'aucun *autre* handle ne mute l'objet dans la fenêtre garde→store demande le
  graphe d'alias complet des `Shared`.

### 6.3 Threads (le pire)

Entre la garde `len < cap` et le store, **un autre thread** pourrait réallouer
`self.data`.

- **Obligation** : pour élider sûrement, prouver qu'**aucun autre thread ne peut
  muter cet ArrayList dans cette fenêtre** → une preuve de **thread-locality**
  (escape analysis : cet objet s'échappe-t-il vers un `spawn` / une frontière
  FFI ?). Si l'objet est partagé entre threads, on **ne peut pas** supposer
  l'invariant localement sans synchronisation — sinon c'est une **data race**, et
  une élision fondée sur une valeur qu'un autre thread a changée entre-temps =
  corruption.
- **Lien avec l'existant** : on a déjà une notion de thread-locality par classe
  (`hir_analyses/thread_locality`, pour le refcount non-atomique). Une élision
  côté-thread devrait **conditionner** le stamp Elided à « objet prouvé
  thread-local », et retomber sur le check dès qu'il peut s'échapper.

**Conclusion de la section** : « que ce soit shared, thread, etc. » ne rend pas
le truc *plus* infaillible-donc-facile — **au contraire**, chaque cas ajoute une
preuve (graphe d'alias, thread-locality) qu'il faut écrire correctement, sous
peine de corruption.

---

## 7. Le piège `setUnchecked` (pourquoi le raccourci stdlib a échoué)

Tentation : dans `add`, remplacer `self.data[self.len] = value` par
`unsafe { setUnchecked(self.data, self.len, value); }` — comme `get`/`set` le
font déjà — pour supprimer le check sans analyse.

**Ça casse la sémantique d'ownership.** Le store **direct** `self.data[i] =
value` n'est pas qu'un accès tableau : c'est **lui** que le *reclaim rewrite*
reconnaît pour stamper `ContainerMove::Consumes` sur le paramètre `value` de
`add` (le **move-in** qui fait que `l.add(s)` prend possession d'un `string`
possédant). Derrière un `setUnchecked(...)` (un appel FFI), ce stamp est perdu →
`ArrayList<string>.add(s)` ne déplace plus `s` → **fuite / double-free**.

Attrapé par `tests/samples/compile_fail/ownership/use_after_add_into_arraylist.axle`
(attend E0501). Un commentaire dans `add()` documente désormais ce piège. Leçon :
**le store direct est porteur de sémantique**, pas un simple accès — donc même
le « raccourci sûr » ne l'était pas, et l'élision côté-compilateur (qui garde le
store direct et stampe juste `check: Elided`) est la **seule** voie qui préserve
le move-in.

---

## 8. La version PRAGMATIQUE (étroite, bornée, faisable)

On n'a **pas** besoin de l'analyse relationnelle générale (polyèdres, alias
complet). Pour le motif ArrayList, une analyse **étroite** suffit :

1. **Appariement de champs** : détecter par classe la paire (`data : T[]`,
   `cap : intN`) où `data` n'est écrit que par `malloc<T>(e)` couplé à `cap = e`.
2. **Invariant de classe syntaxique** : vérifier que *toutes* les écritures de
   `data`/`cap` dans *toutes* les méthodes respectent le motif (établissement +
   préservation). Purement syntaxique/dataflow, pas de point-fixe relationnel.
3. **Narrowing sur garde de champ** : `self.len < self.cap` (extension du
   narrowing actuel, limité à `Local`/`Param`, aux places `Field`).
4. **Fenêtre locale sans intercalé** : n'élider que si, entre la garde et le
   store, il n'y a **aucun appel** ni **aucune écriture** de `data`/`cap` —
   ce qui **exclut mécaniquement** l'aliasing (6.1/6.2) et les threads (6.3),
   puisque sans appel aucun autre code (ni alias, ni thread) ne peut s'intercaler.
5. **Défaut sûr** : rien de prouvé → check gardé (comme aujourd'hui). Monotone
   (n'enlève jamais qu'un check prouvé redondant).

Coût compile-time faible (égalités + scan syntaxique). **Ce n'est pas
"peanuts"** — le risque vit dans les règles (2) et (4) — mais c'est **borné et
faisable**, contrairement à l'analyse relationnelle générale. La condition (4)
est ce qui rend les cas durs 6.1–6.3 **inatteignables** dans le périmètre couvert
(fenêtre garde→store sans appel = pas de canal d'alias/thread), au prix de ne
couvrir que ce motif-là (ce qui est exactement le cas `add`).

---

## 9. Placement dans le pipeline (esquisse)

- **Fait stampé** : `check: BoundsCheckPolicy::Elided` sur le
  `HirLValue::Index` du store (le même champ que les lectures ; codegen
  `mem/index/gep.rs` le lit déjà).
- **Producteur** : soit une nouvelle passe `hir_analyses`, soit une extension de
  `hir_builder/bounds/` (qui possède déjà `BoundsScope`/`LenKey` — à étendre aux
  places `Field`, avec les invalidations 6.x). Dépend de rien de neuf côté
  sérialisation (le stamp est sur un champ HIR existant).
- **Ordonnancement** : après l'appariement de champs et l'analyse de thread-
  locality (si on veut couvrir le cas Shared/thread au-delà de la fenêtre
  locale).

---

## 10. Recommandation

- **Gain** : petit (~3-5%, hors goulot). Le gros du bench était les lectures,
  déjà pris.
- **Voie sûre unique** : l'élision côté-compilateur (le store direct reste, pour
  le move-in ; seul le check saute). Le raccourci `setUnchecked` est exclu (§7).
- **Effort raisonnable** : la version **étroite** du §8 (fenêtre locale sans
  appel intercalé) — pas les 3 cas durs en toute généralité, juste le motif
  `add`. Bornée, égalités, défaut-sûr.
- **À lancer** via @architect avec ce cadrage si on veut la voie compilateur
  pour le principe. Sinon, laissé tel quel : le check reste, correct.

Voir aussi : `.claude/docs/sema/analyses/value-range.md` (le levier
non-relationnel déjà livré), la mémoire `nonneg-range-elision`, et
`hir_builder/bounds/scope.rs` (`LenKey`, le point où l'infra punt sur `Field`).
