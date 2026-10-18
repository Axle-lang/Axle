# 07 — Lecture croisée : ma revue vs celle d'Opus

Une **seconde revue indépendante** (un brief à tickets : phases P0→P4, chaque
item avec un constat, une action, un critère d'acceptation, et des `[DÉCISION]`
à faire valider) a été relue. C'est complémentaire de cette revue-ci, qui est une
**analyse avec verdicts** — l'une dit *quoi faire*, l'autre dit *pourquoi et à
quel prix*.

Ce fichier fait trois choses : il **réconcilie les corpus** (sans quoi les deux
documents semblent se contredire), il **trie** les constats d'Opus en vérifiés /
périmés / à vérifier, et il dit **où je me suis trompé**.

---

## 1. Les deux mesures de smalt venaient de **deux arbres**

Les deux documents publiaient des mesures incompatibles du même dépôt. Ce n'était
pas une erreur de l'un ou de l'autre : **c'étaient deux arbres différents.** Opus
a lu le GitHub ; j'ai lu le **sous-module** `tests/programs/smalt`, en retard de
plusieurs commits.

**Corollaire méthodologique, plus important que la comptabilité** : le dépôt du
compilateur embarque un sous-module **périmé**, et rien ne le signale. Toute
mesure prise dessus décrit un langage d'il y a plusieurs jours. La question
« `let` est-il mutable ? » d'Opus est née exactement de là : il a lu
`let running = true; … running = false;` en même temps que des `let mut`.

Aujourd'hui encore, le sous-module **n'est pas à jour** et `let running = true`
survit dans son README et dans `examples/spinning_cube/src/main.axle` — c'est
**E0004 depuis la 0.17**. Voir [`04`](LANGUAGE_REVIEW_04_VERBOSITE_2026-10-14.md#la-casse-des-renommages).

*(Second écart de corpus, moins grave : Opus décrivait les versions affichées par
le **site déployé**. J'ai lu les **sources** de `docs/src/`. Une partie de ses
contradictions vient donc probablement d'un problème de déploiement ou de cache,
et pas du dépôt : plusieurs des siennes étaient déjà réglées dans les sources.)*

---

## 2. Tri des constats d'Opus

### Vérifiés vrais

| Item | Constat | Ce que j'ai vérifié |
|---|---|---|
| **Q3** | `ArrayList.set` renvoie `bool` | `arraylist.axle` — `set(...) : bool`, `replace` jette. C'est la spec interne qui était fausse |
| **Q2** | `defer` : bloc ou fonction ? | Le bloc (la section « Scope quirk » de `error-handling.md` disait l'inverse et a été retirée) |
| **P0-7** | défauts de trait non greffés hors du crate | la contradiction `oop.md` vs `stdlib/lang.md` a été tranchée : le défaut **est** greffé |
| **P1-8** | `println(bool)` affiche `1`/`0` | corrigé : `println` affiche `true`/`false` |
| **P0-8** | `toString()` ignoré fuit | **FAUX** — mesuré : `allocs=200 frees=200`. La page inventait la fuite |
| **P0-5** | mots réservés muets | `keywords.rs` : liste **plate** contenant `type`, `malloc`, `free`, `of`, `drop`. Rien de contextuel → [`05#5`](LANGUAGE_REVIEW_05_DOC_CODE_2026-10-14.md) |
| **P3-1** | bégaiement des modules | `json::jsonValidate`, `csv::csvField`, `uuid::uuidV4` — exact → [`02`](LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md#le-bégaiement-des-modules) |
| **P0-1** | `@derive` sur `struct` : « accepté et silencieusement ignoré » | **FAUX — dans les deux revues.** Le compilateur le refuse : `E0012`. Voir [`05`](LANGUAGE_REVIEW_05_DOC_CODE_2026-10-14.md), note finale |

### Déjà réglé — le document les présente comme des questions ouvertes

| Item | Ce qu'il dit | État réel |
|---|---|---|
| **Q1** | « `let` est-il mutable ou immuable ? » | **Réglé** : `let` est immuable. La contradiction apparente venait des **deux révisions de smalt**, pas du langage |
| **Q6** | « `Mat4 { }` valide ou erreur de parse ? » | **Résolu et côté langage** : un littéral vide `S { }` est valide. C'est `LIMITATIONS.md` (écrit pour la 0.14) qui est périmé |

### À vérifier avant de ticketer (je n'ai pas pu conclure)

- **P0-2** — `impl Self` jeté quand le trait a plusieurs méthodes. La spec interne
  le documente comme une limite, pas comme un silence. Le **silence** est à
  confirmer du côté de la doc publique.
- **P2-* (design)** et **Annexe B** (les contradictions du site déployé) : à
  re-vérifier contre les **sources**, pas contre le site.

*(Les items touchant le `?` postfixe — `?` décoratif, `?` non obligatoire — sont
**caducs** : le `?` de propagation a été retiré depuis. Voir
[`01`](LANGUAGE_REVIEW_01_SYNTAXE_2026-10-14.md#les-opérateurs).)*

---

## 3. Ce qu'Opus a que je n'ai pas — et que je reprends

Des propositions qui sont de vraies trouvailles d'ergonomie, dont plusieurs sont
**quasi gratuites** :

| # | Proposition | Pourquoi elle est bonne |
|---|---|---|
| **P1-1** | Membre implicite `.Variant` quand le type attendu est connu | `match e.kind { .Quit => … }`, `log::setLevel(.Info)`. Retire le bruit `Enum::` de *tout* un fichier |
| **P1-2** | `fn main() ! E` | Supprime le wrapper `main → try { return run(); } catch …` que smalt répète dans **chaque exemple** |
| **P1-3** | Inférence depuis la cible : `let l : ArrayList<i32> = new ArrayList();` | C'est **la ligne la plus répétée** de toute la documentation |
| **P1-4** | Littéraux `[a, b, c]` → `ArrayList<T>` / `HashMap<K,V>` | Le motif `new` + trois `add` disparaît |
| **P1-5** | Paramètres par défaut | Je l'avais comme manque ; il en donne la syntaxe et la règle |
| **P2-7** | `using x = …` (TS 5.2) | Meilleur que mon « garder `defer` » : il retire des paires `let`/`defer`, et E0511 accepte `using` comme preuve |
| **P1-11** | `p.offset(n)` + `null` assignable à `ptr` | Complète mon `§70` : j'avais `p.champ` et `p + n`, il ajoute le `null` (déjà livré pour les pointeurs de fonction fins, donc l'asymétrie est un oubli) |
| **P4-4** | Découverte automatique des modules | `src/lib.axle` de smalt doit lister **chaque** module pour qu'il soit compilé |
| **P4-6** | `! A \| B` au lieu de `! A, B` | Cohérent avec `T \| null` et `catch e : A \| B` |
| **P4-13** | `extern "C" union` ; dédup des déclarations `extern` | Items FFI réels, dont la dédup (`malloc.1`) |

---

## 4. Ce qu'Opus rate, ou sous-estime

**1. Il ne cite jamais le ledger, donc ses gros chantiers n'ont pas leur
préalable.** Le ledger porte, pour chacun, le mécanisme précis qui bloque — et
il rend plusieurs propositions impossibles telles quelles :

| Sa proposition | Son bloqueur réel (dans le ledger) |
|---|---|
| **P2-1** `trait Iterator<T>` + `for (x of it)` | `[§116]` — `HirTypeDef::Trait` **ne porte pas d'arguments de type**. `class C : Iterator<i32>` **perd le `i32`**, `next` revient en `TypeParam(0)`, et un implémenteur est **rejeté** (E0029) |
| **P2-3** surcharge d'opérateurs par traits | `[§77]` est **bloqué par `[§5.12]`** : la résolution de surcharge ne détecte **aucune ambiguïté**. Livrer la surcharge par-dessus rend des appels silencieusement mal résolus |
| **P2-10** blocs-expressions + `if` en expression | `[§71]` — ce n'est pas de la grammaire : un *tail-store* transfère la propriété, et `drop_insertion` n'a pas la forme |
| **P2-2** conteneurs d'objets par valeur | C'est le chantier « owned collections » ([`§3.2`], E0604) |
| **P4-8** enums imbriqués | `[§78]` — l'union est **inline**, donc un payload récursif n'a pas de taille |
| **P2-6** `==` par défaut sur les valeurs | suppose `@derive` sur struct / enum / génériques — trois ouvertures du graphe de types, dont aucune n'est faite |

Sa conclusion pratique reste la bonne (faire ces choses), mais **l'ordre est
faux** : P2-1 et P2-3 ne peuvent pas démarrer avant §116 et §5.12.

**2. Le `const` non-signé au niveau fichier est absent de son document.**
`const SEED : u32 = 7;` est **E0001** aujourd'hui ([`§20`]), avec un
message *faux*, alors que le même `const` en local passe. C'est à deux `match`
d'être réglé.

**3. Il traite la casse des renommages en P4-10, sous « documenter
async/await comme le chemin par défaut ».** C'est la seule entrée de sa liste
dont le coût s'est déjà matérialisé (une bibliothèque entière à migrer, plus un
site oublié) : elle mérite un item à elle, avec un outil, pas une note de
documentation.

**4. La visibilité.** Il mesure les `pub(crate)` (P4-2) et propose trois
options — bien — mais ne relie pas le chiffre au **défaut** : c'est parce que
« non marqué = privé à la classe » qu'il faut un marqueur sur presque tout. Le
`struct` a déjà le défaut au fichier, pour une raison qui vaut aussi pour une
méthode de classe.

---

## 5. Où **je** me suis trompé

Deux corrections de fond, tranchées en **lançant le compilateur** (`axle check`
sur des programmes jetables — le binaire de l'arbre, jamais le MCP).

0. **`@derive` sur un `struct` n'est pas silencieux.** J'avais écrit qu'il était
   « accepté et ignoré », sur la foi du parser et de `smalt/LIMITATIONS.md`.
   Le compilateur refuse : `E0012`, proprement. C'était aussi le constat d'Opus.
   **Deux revues, un corpus et un étage de code disaient la même chose fausse, et
   aucune n'était le compilateur.** Voir [`05`](LANGUAGE_REVIEW_05_DOC_CODE_2026-10-14.md).

1. **« smalt ne compile plus ».** Vrai du **sous-module** local, faux de l'arbre
   migré — et même là, des sites ont été oubliés (`let running`). Corrigé en
   [`04`](LANGUAGE_REVIEW_04_VERBOSITE_2026-10-14.md#la-casse-des-renommages).

*(La troisième correction de la version d'origine — « j'ai loué `?`, or c'est un
marqueur que sema efface » — a depuis été **résolue par le langage** : le `?`
postfixe de propagation a été retiré. Voir
[`01`](LANGUAGE_REVIEW_01_SYNTAXE_2026-10-14.md#les-opérateurs).)*

---

## 6. Deux désaccords de fond

Là où je ne suivrais pas son brief.

**P2-5 — il propose de *défaire* la 0.17.** Sa proposition : `const` = liaison
immuable, `let` = liaison mutable, `let mut` supprimé. C'est-à-dire revenir à
l'orthographe que la 0.17 vient de retirer — et la justification repose sur Q1,
qui est en fait un artefact de corpus. **`let` immuable par défaut est le bon
choix** : il alimente l'analyse de portée (qui n'existe que sur les immuables,
et qui élide des vérifications de bornes), il attrape les réécritures
accidentelles, et c'est le sens que Rust, Swift et Kotlin ont convergé à donner
au même geste. En revanche **sa seconde moitié est excellente** : `mut` sur un
paramètre devrait dire « la fonction peut modifier l'objet **par n'importe quel
moyen** » — écriture de champ *ou* appel d'une méthode `mut self`. Garder le
modèle, corriger le préfixe.

**P4-7 — fusionner `exception` dans `class`.** La proposition est
`class NotFound : Exception { … }`. Le mot-clé séparé n'est pas une redondance :
il **garantit** qu'une exception n'est pas une classe ordinaire (une `class` ne
peut pas sous-classer `Exception`), et il est le point d'ancrage des contraintes
du modèle (pas de `@derive`, pas de type paramètre, `!` obligatoire au
constructeur). **En revanche le champ `cause : Exception | null`** qu'il propose
au même endroit est un vrai manque — à prendre seul (voir
[`08`](LANGUAGE_REVIEW_08_EXCEPTIONS_2026-10-14.md)).

Deux propositions mineures que je mettrais en attente : **P2-8** (retirer `new`)
et **P3-5** (`T[](n)` pour le dynamique). Toutes deux échangent une information
visible à l'œil contre un mot : `new` dit « il y a une allocation », et
`malloc<T>(n)` nomme l'acte, là où `T[](n)` ressemble exactement au **type**
`T[]`.

---

## 7. Comment je fusionnerais les deux

Le brief d'Opus est **un bon squelette d'exécution** ; cette revue est la
**contrainte et le prix**. Fusion proposée, en gardant son découpage en phases :

| Phase | Contenu | Source |
|---|---|---|
| **0 — Réconcilier** | Les questions Q1–Q6 : en régler 2 (Q1 → artefact de corpus, Q6 → déjà valide), trancher les autres contre les **sources** | les deux |
| **0 bis — Nouveau** | Sous-module smalt : corriger `let running` dans le README et les exemples ; le remettre à jour ; ajouter un garde qui signale un sous-module en retard | **mien** |
| **P0 — Diagnostics silencieux** | Ses items + mes correctifs de surface restants (`const : u32` fichier, mots réservés) | les deux |
| **P1 — Petits changements** | Ses items presque tels quels (`.Variant`, `main`, inférence de cible, littéraux de collection, défauts de paramètre, `panic`/`never`, constantes de type, `offset`/`null`, séparateurs) | **lui, surtout** |
| **P2 — Gros chantiers** | Son ordre, **mais** : §5.12 avant les opérateurs, §116 avant `Iterator<T>`, `drop_insertion` avant les blocs-valeurs | les deux |
| **P3/P4 — Stdlib, modules** | Ses items + bégaiement des modules, `std::system`/`std::sys`, `using`, découverte automatique, `! A \| B`, framework de test | les deux |

---

## 8. Ce que la comparaison apprend, en une ligne

**Deux lectures indépendantes du même langage ont trouvé le même bug imaginaire**
(`@derive` sur un `struct`, refusé par le compilateur), plus des contradictions
de documentation presque disjointes — parce qu'elles ont lu deux corpus
différents (le site et GitHub, contre les sources et le sous-module).

La leçon n'est pas « deux avis valent mieux qu'un » : c'est qu'**une source qui
n'est pas le compilateur, même multipliée par deux, ne le remplace pas**. Le
langage refuse `@derive` sur un `struct` ; le parser, un corpus de plusieurs
dizaines de milliers de lignes et deux revues affirmaient le contraire, chacun
avec une raison différente. C'est le seul point de cet exercice où il a fallu
**exécuter** pour trancher.
