# Revue de la surface syntaxique et de l'API d'Axle — lacunes, état actuel, cible

**Date** : 2026-11-05
**Objet** : cohérence de la syntaxe finale, ergonomie développeur, contrôle bas niveau, déterminisme.
**Périmètre** : la surface *utilisateur* (ce qu'on écrit dans un `.axle`), l'API stdlib visible, et les règles d'ownership/mémoire telles qu'elles sont documentées et implémentées.
**Sources** : `.claude/audit/reviews/LANGUAGE_REVIEW_2026-11-03.pdf` (26 constats I‑01…I‑26), croisé avec `docs/src/` (surface utilisateur), `.claude/docs/` (SSOT interne), et le code `crates/1-frontend` + `crates/2-sema` là où la doc et le parseur divergent.
**Version courte, par l'exemple** : [`axle-api-incoherences-2026-11.md`](axle-api-incoherences-2026-11.md) — 37 fiches, chacune une paire de bouts de code Axle (promesse vs comportement).
**Règle de lecture** : chaque fiche donne **État actuel** → **Pourquoi c'est un problème** (scénario concret, pas un jugement) → **Cible proposée** (syntaxe exacte) → **Réflexion** (coût, migration, alternatives). Les identifiants `M-`, `S-`, `X-`, `L-`, `A-` sont stables et référençables.

> **Vérification du 2026-11-05.** Toutes les affirmations vérifiables ont été confrontées au dépôt : lecture du parseur, de sema, du formatter, et **exécution de programmes de contrôle** avec `target/debug/axle` (0.19.0-dev, f46f889). Le détail sonde par sonde est en §10.2 ; les points restés documentaires en §10.3. Constats **corrigés** après vérification : `for…of` **accepte** `: Iterator<T>` (S‑12 corrigé) ; le `for` C-style n'accepte pas `for (let i = …)` (S‑04 précisé) ; le formateur normalise les parenthèses (S‑04) ; `throw new` est signalé « redundant », pas rejeté pour une autre raison (S‑08) ; `ctor_inline` est une fragilité, pas une divergence constatée (X‑02) ; l'analyse d'atomicité « aveugle aux globals » est une **hypothèse latente**, la surface n'ayant aucun global mutable (X‑05). Constat **ajouté** : M‑20 (`let` / `mut self` — requalifié en sur-promesse documentaire après ton retour : le code applique un modèle de capacité cohérent).

> **Mise à jour du 2026-11-07.** Ont été retirés les constats que le code a livrés depuis la rédaction ou que le ledger porte désormais, et les annexes qui ne les décrivaient plus : `M-04`, `M-05`, `M-06`, `M-09`, `M-10`, `M-12`, `M-14`, et les constats que l'auteur a tranchés dans l'autre sens — `M-02` (un mot `borrow`) et `S-06` (`self` implicite) — (les verbes `share` / `unshare` / `downgrade` / `upgrade`, `new T[n]`, `drop x;`, le refus des qualificatifs de champ), `M-11` et `S-28` (le tableau partagé et la surface `Shared` sont des verbes du langage), `M-03` (suivi au ledger, `§484`). Les fiches restantes sont celles dont l'état décrit tient encore ; la syntaxe de `Shared` qu'elles proposent (`Shared::local`, `Shared::atomic`) précède les verbes et se lit à leur lumière.

---

## 0. Verdict en une page

La base est bonne : `match` exhaustif, `!` dans le type de retour, `| null` opt‑in avec narrowing de flux, `defer`, `T | null` vs `T ! E` comme deux absences distinctes, séparation stricte `::` / `.`, pas de GC. Ce sont les fondations à ne pas toucher (§9).

Le problème n'est pas la quantité de fonctionnalités : c'est que **la surface raconte plusieurs histoires différentes pour la même notion**. Le noyau mémoire en est le pire exemple — exactement le sujet demandé :

| Notion | Combien de vocabulaires aujourd'hui | Où |
|---|---|---|
| « ce paramètre peut écrire » | 2 (`let mut` vs `mut x : T`) + 1 (`mut self`) | `declarations.md:52`, `keywords.md:24` |
| « je te passe la propriété » | 2 (`own x : T`, et le move silencieux d'un store) | `transitions.md:215-230` |
| « nettoyage déterministe » | 5 (`defer`, `finally`, destructeur de portée, `drop x`, rewind d'arène) | `memory.md:477-507`, `error-handling.md:442-487`, `jumps.rs:84-93` |
| « l'accès a échoué » | 4 (`get → T \| null`, `set → bool`, `removeAt → throw`, `a[i] → abort`) | `tour.md:1087-1093` |
| « deux valeurs égales » | 5 (`==` convertit, `===` même type, `equals()`, `==` de string par contenu, `==` d'enum par tag) | `tour.md:487-517`, `conventions.md:378-381` |
| « la valeur est absente » | 2 (`T \| null` utilisateur, `Nullable<T>` dans la doc interne) | `tour.md:290-307`, `transitions.md:51-56` |

**Constat structurel.** Axle a choisi « les mots de l'usage » (`mut`, `own`, `shared`, `new`) plutôt que des types, et l'inférence (tier, refcount, move) là où un mot explicite aurait suffi. Chacun de ces choix est défendable isolément ; mis bout à bout, ils produisent des règles qui **dépendent du contexte plutôt que de ce qui est écrit** :

- `mut p : Point` écrit le caller sur une `class`, une copie locale sur un `struct` ;
- `h.w = mine` déplace ou copie selon le **type** de `mine`, pas selon la syntaxe ;
- `own c : Shared<Cache>` ne déplace rien : c'est un incrément de compteur ;
- ajouter un `spawn` ailleurs dans le programme rend atomiques **tous** les refcounts d'une classe ;
- ajouter un appel ailleurs peut supprimer l'inc/dec d'un paramètre `Shared<T>` (heuristique `Borrows`/`Consumes`).

C'est cela qui casse l'ergonomie et le déterminisme : le développeur ne peut pas lire une ligne et savoir ce qu'elle fait ; il doit connaître une analyse globale, et cette analyse change quand il édite un fichier sans rapport.

**Plan de correction proposé** (détail §6, feuille de route §7) : garder les fondations, et appliquer quatre règles de propreté —

1. **Un mot = un contrat.** Pas de `mut` qui veut dire trois choses, pas de `own` qui ne déplace pas, pas de qualificatif mort.
2. **Ce qui se passe est écrit là où ça se passe.** Le move, le tier forcé, la destruction anticipée, le choix d'atomicité : un mot au site, pas une inférence globale invisible.
3. **L'inférence est un défaut, jamais une obligation.** `new T(…)` reste automatique ; `new heap T(…)` permet de verrouiller quand on veut du bas niveau.
4. **Un besoin = un canal.** Une égalité, un protocole d'erreur par intention, un système de nettoyage, une grammaire d'annotation.

---

## 1. Grille de lecture

Chaque fiche est notée sur quatre axes, avec une sévérité :

| Axe | Question | Ce qui compte comme défaut |
|---|---|---|
| **Cohérence** | Deux constructions voisines disent-elles la même chose ? | une notion, plusieurs orthographes ; un mot, plusieurs sens ; une règle qui dépend du type sans le dire |
| **Ergonomie** | Peut-on écrire la ligne juste sans documentation ? | surprise au point d'appel, diagnostic qui ne dit pas quoi faire, cérémonie obligatoire |
| **Contrôle bas niveau** | Peut-on décider ce que la machine fait ? | tier, alignement, destruction, bornes, layout, absence de `unsafe` ciblé |
| **Déterminisme** | La même source produit-elle toujours la même exécution ? | analyses globales, heuristiques de site, politiques d'échec différentes par tier |

**Sévérités** : `S1` casse un programme correct ou cache une ressource (fuite/UAF) ; `S2` piège quotidien, contournable mais coûteux ; `S3` incohérence de surface, pas de bug ; `S4` finition.
**Effort** : `S` = jours, `M` = semaines, `L` = mois.
**Breaking** : `oui` = du code existant cesse de compiler ou change de sens ; `non` = additif ; `doc` = documentation seule.

### Tableau de synthèse

| ID | Constat | Sév. | Effort | Breaking |
|---|---|---|---|---|
| M-01 | `mut` porte quatre contrats ; sur `struct` la mutation est silencieusement perdue | S1 | M | oui |
| M-07 | Le move au store dépend du type, pas de la syntaxe | S1 | M | oui |
| M-08 | `own self` interdit sur `Shared<T>` alors que `unshare` existe | S3 | S | non |
| M-13 | Aucun moyen de forcer stack/arena/heap : le tier est une décision globale invisible | S1 | M | non |
| M-15 | Fuite silencieuse du getter (`return self.field`) documentée comme conception | S2 | M | oui |
| M-16 | `Borrows`/`Consumes` inféré par site d'appel : la perf d'une signature dépend de ses appelants | S2 | M | non |
| M-17 | Captures de lambda : scalaires + `Shared` seulement, `self` interdit, imbrication interdite, `async` interdit | S2 | L | non |
| M-18 | Pas de `Never` ; `panicMsg : void` ; trois aborts non rattrapables | S2 | S | non |
| M-19 | Alias mutable non rejeté ; `mut` n'est pas exclusif | S2 | L | non |
| X-01 | Ajouter un `spawn` rend atomiques tous les refcounts d'une classe, globalement | S2 | S | non |
| X-02 | `ctor_inline` change la reconnaissance du move d'arguments | S2 | S | non |
| X-03 | `defer` par bloc, `finally` par construction, destructeur par portée, dtor d'arène au rewind | S2 | M | non |
| X-04 | Politique d'OOM différente par tier | S2 | S | non |
| X-05 | `Shared` publié par un global : hypothèse latente, inatteignable tant que les globals sont des constantes | S3 | S | non |
| X-06 | Élision `refcount_pair_is_net_zero` : ajouter une lecture change les ops émises | S3 | M | non |
| S-01 | `==` convertit ; `===` même type ; 5 régimes ; agrégats refusés | S1 | M | oui |
| S-02 | `==` convertit silencieusement (widening, nullable) | S2 | S | oui |
| S-03 | Division flottante par zéro : abort, anti‑IEEE | S1 | S | oui |
| S-04 | Parenthèses optionnelles partout : `if cond` / `if (cond)`, `match (x)` / `match x`, `for` C-style non documenté | S2 | S | oui |
| S-05 | `:` a sept rôles, deux conventions d'espacement | S3 | M | oui |
| S-07 | Liste de supertypes à trois sémantiques (base / traits / backing) | S2 | S | oui |
| S-08 | `throw X(…)` mais `new X(…)` interdit hors throw | S2 | S | oui |
| S-10 | `const` / défaut de struct / défaut de classe : trois évaluateurs constants | S3 | S | non |
| S-11 | `if` est une instruction, `match` et `?:` sont des expressions | S2 | M | non |
| S-12 | `for…of` refuse string et range en variable | S2 | S | non |
| S-13 | Pas de labels de boucle | S3 | S | non |
| S-14 | Deux orthographes de chaîne littérale, toutes deux interpolantes | S3 | S | oui |
| S-15 | Labels d'arguments figés (pas de réordonnancement), pas de valeurs par défaut | S2 | M | partiel |
| S-16 | Pas d'ADT récursifs (payload d'enum porteur refusé) | S1 | M | extension |
| S-17 | `@derive` limité aux classes non génériques | S2 | S | non |
| S-18 | Quatre protocoles d'erreur pour un même hors-bornes | S2 | M | oui (stdlib) |
| S-19 | Protocole « valeur » du `catch`-expression : dernière instruction `value;` obligatoire | S3 | S | partiel |
| S-20 | `panicMsg` sans type `Never` | S2 | S | non |
| S-21 | Trois grammaires d'arguments d'annotation (`@derive(A)`, `@vectorize(width: 4)`, `@link(symbol = "x")`) | S3 | S | non |
| S-22 | `E0001` fourre-tout : huit diagnostics sous un code | S2 | M | non |
| S-23 | Orthographes courtes de modules, résolues par unicité globale | S2 | S | oui |
| S-24 | `type X = Y` n'est pas un alias transparent (TypeId propre, struct wrapper) | S2 | S | oui |
| S-25 | `print` / `println` / `Console::print` / `PrintWriter.print` : quatre niveaux pour un verbe | S3 | S | non |
| S-26 | Accès : `.length` propriété pour `string`, `size()` méthode pour les collections | S3 | S | non |
| S-27 | `char` UTF‑32, `string` UTF‑8, `s.length` en codepoints, `s.byteLength` en octets, pas d'itération sur `string` | S2 | M | non |
| S-29 | `@derive(ToString)` + `.toString()`, `@derive(Eq)` + `.equals()` vs `==` | S3 | S | non |
| S-30 | `Thread` hors prelude alors que `Future` y est ; `malloc` est un mot-clé du langage | S2 | S | oui |
| L-01 | Alignement >16 non honoré ; `@align` absent | S2 | M | non |
| L-02 | `@layout(packed)` existe, mais pas de contrôle de layout hors `extern "C"` | S3 | S | non |
| L-03 | Bornes non désactivables localement ; arithmétique de wrapping non choisissable | S2 | M | non |
| L-04 | Pas d'asm inline, pas de volatile, pas de barrières mémoire exposées | S1 | L | non |
| L-05 | `sizeof`/`offsetof` seulement au voisinage de `extern "C"` | S3 | S | non |

> **Note de méthode.** Les constats `S-01` à `S-23` recoupent le PDF ; ils sont ici **vérifiés dans le dépôt** (références en §10) et reformulés avec une cible. Les constats `M-`, `X-`, `L-`, `A-` sont nouveaux : le PDF audite la doc du site, il ne descend pas dans le noyau mémoire ni dans le parseur.

---

## 2. Le noyau mémoire : `mut`, `own`, `borrow`, `Shared`

C'est la zone la plus critique et la plus incohérente. Les transitions de `Shared` s'écrivent désormais en verbes (`share`, `unshare`, `downgrade`, `upgrade`), la libération manuelle en `drop x;`, et les qualificatifs de champ morts sont refusés ; ce qui suit est ce qui reste du croisement de vocabulaires :

```
let mut x : T                 // binding réassignable
let mut (a, b) = …            // un seul mut pour plusieurs noms
fn f(mut p : T)               // borrow mutable (mais copie si T est un struct)
fn f(own p : T)               // move
fn m(mut self)                // receiver mutable
fn m(own self)                // receiver consommé (interdit sur Shared, E0504)
share new T(…) / share x      // allocation ou conversion vers Shared<T>
Shared<T>                     // type refcounté
unshare s                     // Shared → own | null, consomme le handle
downgrade s / upgrade w       // Shared ↔ Weak
```

Le lecteur doit encore retenir que `mut` porte plusieurs contrats (M‑01), que `own` est un préfixe de paramètre qui ne déplace rien sur un `Shared<T>` (M‑03, suivi au ledger) et que le move au store dépend du type (M‑07).

### M-01 — `mut` porte quatre contrats, et sur un `struct` la mutation est perdue

**État actuel.**

```axle
let mut n : i32 = 0;                 // (1) binding réassignable
fn translate(mut rect : Rectangle, dx : f64) { rect.w = rect.w + dx; }  // (2)
pub fn rename(mut self, name : string) { self.name = name; }            // (3)
let mut (q, r) = divmod(17, 5);      // (4) un mut couvre tous les noms
```

Le canal (2) est documenté comme « le callee peut écrire à travers l'argument » (`declarations.md:226`). Mais un `struct` est un **type valeur** : « assigning a struct, passing it to a function, or reading it into a derived literal **copies** every field » (`classes-and-structs.md:143-149`). Donc :

```axle
struct Point { x : f64; y : f64; }
fn shift(mut p : Point) { p.x = p.x + 10.0; }   // écrit dans une copie

fn main() : i32 {
    let p = Point { x: 1.0, y: 2.0 };
    shift(p);
    // p.x vaut toujours 1.0 : aucune erreur, aucun avertissement.
}
```

Alors que pour une `class` :

```axle
class Box { pub x : f64; }
fn shiftBox(mut b : Box) { b.x = b.x + 10.0; }  // écrit dans l'objet du caller
```

et que pour un `struct` **receiver**, la mutation est visible :

```axle
struct P { x : i32; fn bump(mut self) { self.x = self.x + 1; } }
p.bump();     // visible : le receiver est passé par pointeur vers le stockage du caller
```

Trois comportements pour le même mot : visible (class), perdu (struct param), visible (struct receiver). Un développeur venu de C#/Kotlin/TS écrira le `struct` param en croyant au `ref` ; il n'aura aucun diagnostic.

**Pourquoi c'est un problème.** C'est le pire type de bug : le code compile, ne fait rien, et le test qui devrait échouer passe parce que la valeur d'origine est restée intacte. La règle dépend du mot-clé de déclaration (`class` vs `struct`), pas de la ligne de code.

**Cible proposée (recommandée) — `mut` est un vrai `inout` pour tous les types.**

```axle
fn shift(mut p : Point) { p.x = p.x + 10.0; }   // passe un pointeur vers le stockage du caller
```

La mutation est visible pour `struct`, `enum`, `class`, primitive. L'ABI est celle qu'utilise déjà `mut self` sur un `struct` (receiver par pointeur vers le stockage du caller, `classes-and-structs.md:240-248`). Aucun cas particulier.

**Alternative (si l'ABI ne suit pas) — refuser `mut` sur un type valeur non-receiver.**

```axle
fn shift(mut p : Point) { … }   // E0284 : a value-type parameter cannot be mutated in place
                                // hint: return the new value — `fn shifted(p : Point) : Point`
```

C'est moins bon : cela transforme une mutation banale en cérémonie de retour, et cela rend `mut` inutilisable sur la moitié des types.

**Réflexion.** Le nom `mut` reste surchargé entre binding et paramètre. La solution la plus propre à long terme est de réserver `mut` au binding et au receiver, et de nommer le paramètre `inout` :

```axle
let mut n = 0;              // binding
fn rename(inout self, …)    // receiver
fn shift(inout p : Point)   // paramètre
```

C'est une rupture de vocabulaire (des centaines de `mut` dans les samples), mais elle rend chaque ligne lisible sans connaître le type. Si on ne veut pas payer ce prix maintenant, garder `mut` mais **uniformiser la sémantique** (option recommandée) suffit à supprimer le piège.

**Effort** : M · **Breaking** : oui · **Priorité** : P0 (bug silencieux).

---

### M-07 — Le move au store dépend du type, pas de la syntaxe

**État actuel.** `transitions.md:215-230` donne la règle réelle d'un `place = value` :

| Type de la valeur | Verdict | Effet sur la source |
|---|---|---|
| buffer ou objet de classe | `Sole` | le store prend la valeur, le binding est déplacé |
| `Shared<T>` ou `string` | `Retained` | le store co-possède, le binding reste |
| type valeur n'ownant rien | `Nothing` | copie, rien ne bouge |
| type valeur ownant une ressource | `Retained` | la copie nomme la ressource, le caller la garde |

Donc ces trois lignes ont trois sémantiques différentes sans qu'un mot ne les distingue :

```axle
h.buf    = mine;      // MOVE : `mine` est consommé, toute lecture ensuite est E0501
h.name   = myString;  // RETENTION : `myString` reste lisible
h.point  = myPoint;   // COPIE : `myPoint` reste lisible
```

Et symétriquement, une **lecture** de champ n'est jamais un move :

```axle
let w = h.buf;        // ALIAS : `w` pointe le buffer de `h`
                      // si `h` meurt avant `w`, UAF ; si `h` est libéré, double free
```

La distinction est une propriété du **type** (`Keep::of_stored_type`), pas du site. Le développeur ne peut pas voir, à la ligne, laquelle des quatre s'applique ; il doit connaître la table.

**Vérifié : exécution.** `v1` (`h.w = mine` sur un `i32[]`, puis `mine[0]`) → **E0501** ; `v2` (`h.s = mine` sur un `string`, puis `mine.length`) → compile et s'exécute. Le même `=`, deux contrats. Le diagnostic de `v1` dit d'ailleurs « consumed by an `own` argument » alors qu'il n'y a **aucun argument `own`** dans le programme : le message décrit un mécanisme interne, pas ce que l'utilisateur a écrit.

**Pourquoi c'est un problème.** C'est la source du bug « field-read alias is not a move » documenté dans la mémoire du projet : on lit `local = obj.field`, l'objet est détruit à la fin de l'itération, et `local` devient un pointeur mort. Le compilateur ne le refuse pas parce qu'il ne suit pas la durée de vie du conteneur. Un move implicite est aussi **non greppable** : chercher les transferts de propriété dans un diff est impossible.

**Cible proposée.** **Le move s'écrit au site qui le fait.**

```axle
h.buf   = move mine;       // transfert explicite ; `mine` devient invalide
h.name  = myString;        // règle de type : co-possédé (string)
h.point = myPoint;         // copie

let w = &h.buf;            // un alias est explicite, et sa durée de vie est liée à `h`
                           // (ou refusé s'il sort de la portée de `h`)
```

- `move` est autorisé sur toute expression de valeur possédée : `f(move x)`, `h.w = move x`, `return move x` (redondant mais lisible).
- Sans `move`, un store d'une valeur possédée qui n'est pas Copy **copie ou refuse** ; il ne déplace plus silencieusement. Pour les types qui ne peuvent pas être copiés sans coût (buffer), le compilateur exige `move`.
- Une lecture de champ produit une **référence** (`&h.buf`) ou une copie ; jamais un alias possédé implicite.

**Réflexion.** C'est le changement le plus coûteux de la liste, perché sur le modèle de propriété existant. Une version additive est possible :
1. Accepter `move` partout (parseur + HIR) sans changer la sémantique actuelle.
2. Émettre un avertissement quand un store déplace sans `move`.
3. Basculer l'avertissement en erreur à la v1.

Cela laisse du temps aux samples et au stdlib. Le gain est double : lisibilité et greppabilité (`git grep 'move '` liste tous les transferts).

**Effort** : M · **Breaking** : oui (P2) · **Priorité** : P1.

---

### M-08 — `own self` interdit sur un receiver `Shared<T>`

**État actuel.** `shared-refcount.md:42` et `shared.md:204-206` : une méthode `own self` sur une classe appelée à travers un handle `Shared<T>` est refusée **E0504**, parce qu'elle prendrait l'objet à tous les autres handles. C'est correct. Mais la seule façon de récupérer la propriété unique est `unshare s`, un verbe préfixe.

```axle
let s = share new Cache();
let u = unshare s;                 // seule porte
```

Si la classe déclare `fn consume(own self)`, on ne peut pas l'appeler sur `s` ; il faut d'abord `unshare s`, puis `u.consume()` — deux étapes, dont la première peut échouer au runtime.

**Pourquoi c'est un problème.** L'utilisateur voit une méthode `own self` dans la classe et pense qu'elle est appelable ; le compilateur la refuse avec un code dédié (E0504), mais le message doit expliquer la séquence `try_unwrap` + appel. Aujourd'hui, la doc le dit, le diagnostic moins.

**Cible proposée.** Garder le refus (il est sain), et **rendre le hint exécutable** :

```
E0504 : `consume` takes `own self`, but `c` is a `Shared<Cache>` — another handle may exist.
        hint: `let u = unshare c; if (u != null) { u.consume(); }`
```

**Réflexion.** On pourrait aussi autoriser `own self` sur `Shared<T>` en le faisant abaisser à `unshare self` : la méthode échouerait au runtime si un autre handle existe, ce qui est un piège (un `own` qui peut échouer). Mieux vaut garder l'erreur de compilation et rendre le chemin explicite.

**Effort** : S · **Breaking** : non.

---

### M-13 — Aucun moyen de forcer stack / arena / heap : le tier est une décision globale invisible

**État actuel.** Le tier est choisi par l'analyse d'échappement (`escape-analysis.md:16-71`, `tiers/overview.md:33-65`) :

1. `new T(…)` est d'abord `HeapAlloc` ;
2. s'il n'échappe pas, `StackAlloc` ;
3. s'il échappe à la portée mais pas à la frame, `ArenaAlloc` ;
4. sinon il reste `HeapAlloc` ;
5. `share new T(…)` est `SharedAlloc`.

L'utilisateur ne peut **rien** forcer. Les conséquences concrètes :

- **Un gros objet local peut être promu sur la stack**, ce qui peut dépasser la stack du thread pour un buffer de plusieurs Mo : le programme plante à l'exécution, sans que rien dans la source ne le laisse prévoir.
- **Ajouter un `return` ou un `throw` demote silencieusement** une allocation de stack vers heap : un changement de perf visible, invisible dans le diff.
- **Ajouter un `spawn`** dans une fonction sans rapport rend atomique le compteur d'une classe (X-01).
- **Aucun moyen d'auditer le tier** dans le code source ; il faut `axle build --emit=hir` et lire le HIR (une ligne `stack Point(…)` / `new Point(…)`), ce qui n'est pas une pratique de développement normale.
- **Aucun moyen de dire « ne promeus pas »** pour un objet dont on sait qu'il doit rester sur le heap (adresse stable pour l'FFI, gros buffer, debug).

**Pourquoi c'est un problème.** C'est la perte de contrôle bas niveau la plus directe : le langage promet « no GC, deterministic cleanup », mais la **localisation** — qui détermine le coût, la durée de vie, et la stabilité d'adresse — est entièrement déléguée à une analyse globale. Le développeur ne peut pas écrire une ligne qui dit « cet objet va sur le heap », ni une ligne qui dit « cet objet va dans l'arène de cette requête ».

**Cible proposée.** **`new` accepte un qualificatif de tier, exactement comme `shared` aujourd'hui.**

```axle
let auto  = new Point(3, 4);         // inférence (comportement actuel)
let st    = new stack Point(3, 4);   // force la stack ; erreur si l'objet échappe
let ar    = new arena Point(3, 4);   // force l'arène de la frame
let hp    = new heap Point(3, 4);    // force le heap possédé, jamais promu
```

- Un tier forcé est **vérifié** : `new stack x` retourné par la fonction est une erreur de compilation (« a stack-pinned value cannot escape its frame »), pas une promotion silencieuse. C'est la différence entre une annotation et un vœu.
- `new heap` garantit l'adresse stable et la non-promotion — utile pour l'FFI et pour les gros buffers.
- `new arena` rend explicite l'arène que l'analyse choisit aujourd'hui ; il permet aussi d'écrire `arena { … }` comme portée de reset (voir X-03).

Et un bloc explicite pour l'arène :

```axle
arena {
    let tmp = new arena Buffer(4096);
    process(tmp);
}   // reset de l'arène à la sortie du bloc, destructeurs d'abord
```

**Réflexion.** Le qualificatif `new <tier>` est la seule extension qui reste cohérente avec `share new` existant. L'alternative — des annotations `@stack` / `@heap` sur la déclaration — est moins bonne : le tier est une propriété de l'**allocation**, pas du binding, et une annotation sur le `let` ne dit pas quelle expression l'a produite. Le mot au site de `new` est la bonne maille.

Le coût d'implémentation est réel mais borné : le HIR a déjà les quatre variantes (`StackAlloc`, `ArenaAlloc`, `HeapAlloc`, `SharedAlloc`, `tiers/overview.md:22-29`) et l'analyse estampille déjà `AllocEscape`. Il s'agit de **court-circuiter l'analyse** quand un tier est écrit, et de produire un diagnostic si l'analyse contredit le choix.

**Effort** : M · **Breaking** : non (additif) · **Priorité** : P1.

---

### M-15 — La fuite silencieuse du getter est documentée comme conception

**État actuel.** `philosophy.md:95-102` :

> « A getter that returns an owned field (`return self.buf;`) is admitted. So a caller can hold a reference into an object it owns. When that reference is returned out of the scope that owns the object, the program is kept safe by **withholding the owner's teardown**, not by refusing it. **The owner then leaks**, whichever way the result is spelled. »

Donc :

```axle
class Holder {
    buf : i32[];
    fn data(self) : i32[] { return self.buf; }   // admis
}

fn leak() : i32[] {
    let h = new Holder(…);
    return h.data();       // `h` n'est pas détruit -> la fuite est "sûre"
}
```

Le compilateur choisit la fuite plutôt que le double-free. C'est le bon côté de la conservativité, mais c'est **une fuite dans un idiome parfaitement normal**, et rien ne la signale.

**Pourquoi c'est un problème.** Un getter qui retourne un champ est un motif quotidien. La conséquence est une fuite de l'objet entier (pas seulement du champ), silencieuse, qui ne se voit qu'avec un profileur. La doc la présente comme un choix assumé, ce qui est honnête mais ne rend pas le code correct.

**Cible proposée.** Rendre le cas **visible et corrigeable** :

1. **Le getter qui retourne un champ possédé est une erreur** (**E0519**) avec un hint :
   ```
   E0519 : `data` returns the owned field `buf`, so the caller would outlive its owner.
           hint: return `Shared<T>`, or `return copy self.buf;`, or declare `fn data(own self)`.
   ```
2. Ou, si l'on veut garder l'idiome, exiger un marqueur explicite :
   ```axle
   fn data(self) : borrow i32[] { return self.buf; }   // emprunt, durée liée à `self`
   fn data(self) : i32[]        { return copy self.buf; } // copie
   ```

La première option est plus propre : un getter qui retourne un champ possédé n'a pas de sens sans dire **comment** la valeur survit au propriétaire.

**Réflexion.** C'est un cas où le langage doit choisir entre « accepter et fuir » et « refuser et expliquer ». La doctrine du dépôt (« une erreur, pas une fuite ») penche pour refuser. Le coût est une migration des getters existants, qui sont probablement peu nombreux dans la stdlib.

**Effort** : M · **Breaking** : oui · **Priorité** : P1.

---

### M-16 — `Borrows` / `Consumes` inféré par site d'appel : la signature dépend de ses appelants

**État actuel.** `shared-refcount.md:126-135`. Chaque paramètre `Shared<T>` porte un `rc_convention` :

- défaut `Consumes` : le callee est supposé co-posséder, donc chaque store fait un inc et le caller passe une référence possédée ;
- `Borrows` seulement si **deux preuves** tiennent : non-rétention dans le corps, et **caller-dominance** — chaque site d'appel observé passe une place stable (local/param/self à travers des projections) ;
- un paramètre sans site d'appel observé (API publique, méthode, constructeur, trait) reste `Consumes`.

Conséquence : **ajouter un appel** dans une autre fonction peut changer la convention d'un paramètre, donc les inc/dec émis, donc la performance. Le contrat de la fonction change sans que sa signature change.

**Pourquoi c'est un problème.** C'est du déterminisme de performance : la même fonction, le même corps, les mêmes appelants connus produisent un code différent selon le set d'appels que l'analyse voit. Pire, la règle est **non locale** : un utilisateur d'une bibliothèque ne peut pas savoir si son appel est « dominant » ni si son ajout a supprimé une élision.

**Cible proposée.** **La convention est écrite, pas inférée.**

```axle
fn process(borrow cache : Shared<Cache>) { … }   // inc/dec élidés, prouvé par le corps
fn keep(consume cache : Shared<Cache>) { … }      // inc à l'appel, dec chez le callee
```

- `consume` est le défaut actuel, explicite.
- L'analyse de caller-dominance disparaît : elle optimise un cas que le mot `borrow` rend déjà sûr.

**Réflexion.** On peut garder l'inférence comme **optimisation** (émettre moins d'ops quand c'est prouvé) sans changer le contrat : le mot dirait la sémantique, l'analyse ne ferait que retirer des ops mortes. Mais alors il faut que l'élision soit **stable** : ne jamais dépendre des callers. La règle « un paramètre sans site d'appel garde Consumes » doit disparaître au profit d'un défaut fixe.

**Effort** : M · **Breaking** : non (les mots sont additifs) · **Priorité** : P2.

---

### M-17 — Les captures de lambda sont un sous-ensemble arbitraire

**État actuel.** `tour.md:992-1012` :

| Forme refusée | Erreur |
|---|---|
| paramètre sans type ni contexte | E0730 |
| capture d'une valeur owning / non scalaire | E0731 |
| écriture dans une binding capturée | E0733 |
| closure capturante passée à `spawn` ou vivante à travers `await` | E0734 |
| lambda référençant `self`, ou lambda imbriquée capturante | E0700 |
| `async (params) => body` | erreur de parse |

Seuls les scalaires et les `Shared<T>` sont capturables. Une lambda qui veut capturer un `struct` copiable, un `string`, un `i32[]`, un `self`, ou simplement en imbriquer une autre, est refusée. Pour un langage qui met les lambdas dans sa surface, c'est une fonctionnalité à moitié livrée.

**Pourquoi c'est un problème.** Toute API qui prend un callback et veut capturer un contexte (un buffer, un compteur, `self`) oblige à passer par des paramètres explicites ou `Shared<T>` — c'est-à-dire à changer la signature de l'API. Les `spawn`/`await` refusent les closures capturantes, donc le code asynchrone ne peut pas utiliser de lambdas.

**Cible proposée.** Une feuille de route par étapes (celle du PDF I‑23, complétée) :

1. **Capture par valeur de tout type copiable** (`struct`, `enum`, `i32[]` via copie profonde ou `Shared`) — E0731 tombe pour ces types.
2. **Capture explicite du `self`** : `fn f(self) { let cb = (x) => self.n + x; }` capture `self` par référence comptée si c'est un `Shared`, par copie si c'est un `struct`/`enum`, par erreur explicite sinon. E0700 tombe pour `self` seul.
3. **Capture `move`** pour les valeurs possédées : `let cb = move (x) => buf[x];` — le mot `move` de M-07.
4. **Lambda imbriquée** : autoriser une lambda capturante dans une lambda capturante, l'environnement étant aplati.
5. **`async` lambda** : soit l'implémenter (`async (x) => …` = `async fn` locale), soit le documenter comme un manque définitif avec un message dédié (aujourd'hui : erreur de parse brute).

**Réflexion.** La capture par valeur d'un `i32[]` est un piège (copie profonde coûteuse) ; il vaut mieux la refuser et exiger `Shared`, ou la rendre explicite (`copy`). La capture de `self` est le point le plus utile : sans elle, les callbacks orientés objet sont impossibles.

**Effort** : L · **Breaking** : non (extension).

---

### M-18 — Pas de `Never` ; `panicMsg : void` ; trois aborts non rattrapables

**État actuel.** `error-handling.md:593-616` :

- `panicMsg(msg)` est une fonction FFI de `std::ffi::runtime`, typée `: void` ;
- « Axle has no diverging / `Never` type », donc elle ne peut pas remplir un slot de valeur ;
- une division par zéro non littérale, un `a[i]` hors bornes, un OOM, un overflow de refcount **abortent** le processus ; aucun `catch` ne les intercepte.

Conséquences concrètes :

```axle
fn f(x : i32 | null) : i32 {
    if (x == null) { panicMsg("null"); }
    return x.value;      // le flow ne sait pas que la branche est morte
}
```

Le narrowing ne peut pas s'appuyer sur l'abort ; le compilateur considère la suite vivante. Pour obtenir un narrowing, il faut `throw` une exception (coût d'unwind) ou dupliquer un `if`.

**Pourquoi c'est un problème.** `panic` est le seul moyen de dire « ce chemin ne retourne pas » ; sans `Never`, il est inutilisable dans une expression, ne narrow pas, et ne se compose pas avec `??`, les lambdas, ou les `match` exhaustifs. C'est une lacune de typage, pas de sucre.

**Cible proposée.** Une intrinsèque préimportée, typée `Never` :

```axle
fn f(x : i32 | null) : i32 {
    if (x == null) { panic("null"); }   // `panic(msg) : Never` — branche non retournante
    return x.value;                     // narrowing appliqué
}
```

- `panic` est une **expression** de type `Never` (compatible avec tout slot, comme `throw`).
- Elle n'entre pas dans le contrat `!` (ce n'est pas une exception).
- `panicMsg` reste un alias FFI déprécié (il est utilisé par la stdlib, `tour.md:1059`).

**Réflexion.** `Never` sert aussi à `throw` (une expression `throw` devrait être `Never`, pas `void`), aux `match` exhaustifs sur un `Never` (absurde), et aux fonctions qui ne retournent jamais (`exit()`). C'est une brique de typage manquante, pas un confort.

**Effort** : S · **Breaking** : non · **Priorité** : P1.

---

### M-19 — Alias mutable non rejeté ; `mut` n'est pas exclusif

**État actuel.** `philosophy.md:82-90` et `:162-167` : deux `mut` borrows du même objet ne sont pas rejetés ; le lattice est « branch-aware, not value-aware ». Le compilateur ne s'appuie pas sur leur absence : `noalias` n'est émis que pour un paramètre `own` seul.

```axle
fn f(mut a : Cache, mut b : Cache) { a.n = 1; b.n = 2; }
let c = new Cache();
f(c, c);        // accepté : deux mut sur le même objet
```

**Pourquoi c'est un problème.** Ce n'est pas un bug de compilation (le compilateur est conservateur), mais c'est une **promesse d'ergonomie** qui n'est pas tenue : un développeur venu de Rust croit que `mut` est exclusif et que le compilateur l'empêchera de faire deux mutations concurrentes. Ici, `mut` veut seulement dire « peut écrire », pas « écriture unique ». La doctrine du « no borrow checker » est assumée, mais il faut alors **nommer le contrat** : `mut` = accès en écriture, pas exclusivité.

**Cible proposée.** Deux options, à trancher :

- **A (recommandé)** : garder la sémantique actuelle et **écrire la règle** dans la doc utilisateur, à côté de `mut` : « `mut` n'est pas exclusif ; deux `mut` sur un même objet sont acceptés ; ne les utilisez pas pour prouver une unicité — utilisez `own`. » Et renommer l'axe dans les docs internes : `MutBorrow` plutôt que « mutable borrow » (qui évoque `&mut`).
- **B** : introduire `unique` / `exclusive` pour un accès prouvé unique, et réserver `mut` à l'écriture non exclusive. Plus coûteux, mais rend `noalias` explicite.

**Réflexion.** L'option A suffit tant que la doc ne promet pas l'exclusivité. Le vrai risque est de laisser croire que `mut` est un `&mut` Rust ; c'est le genre de faux ami qui produit des data races. Le diagnostic de `spawn` (E0509) protège déjà la fuite inter-thread, mais pas la mutation concurrente d'un `Shared` (X-05).

**Vérifié : exécution** (n1, n2 : deux `mut` sur le même objet compilent et s'exécutent).

---

## 3. Déterminisme : ce qui change sans qu'on touche à la ligne

### X-01 — Un `spawn` ailleurs rend atomiques tous les refcounts d'une classe

**État actuel.** `shared-refcount.md:166-174` et `refcount-and-transitions.md:83-103`. L'analyse de localité de thread est **par classe** :

- elle part des sites `spawn` / `Thread::run` / `Thread::create` et des signatures `extern` ;
- elle ferme sur le graphe des champs ;
- `thread_local = universe \ escaping` ;
- l'atomicité est estampillée sur chaque `RefcountInc` / `RefcountDec` (`Atomic` ou `Plain`).

Donc :

```axle
class Node { … }
fn hot() { let a = share new Node(); for (…) { let b = a; … } }  // Plain
// … quelqu'un ajoute ailleurs :
fn startup() { spawn worker(); }   // si `worker` touche Node, tout `Node` devient Atomic
```

Le coût de `hot()` change à cause d'une ligne ajoutée dans une autre fonction. La décision est *over-approximée* : un `spawn` dont la cible ne touche jamais l'objet suffit.

**Pourquoi c'est un problème.** Une optimisation qui dépend du programme entier est une optimisation non locale ; elle rend les benchmarks instables et les régressions impossibles à bisecter. Le développeur ne peut pas dire « ce `Shared` est local, laisse-le non atomique ».

**Cible proposée.** Un choix explicite, par construction :

```axle
let n = Shared::local(Node());    // promesse utilisateur : jamais partagé entre threads
                                  // prouvée par sema (erreur si le handle atteint un spawn)
let n = Shared::atomic(Node());   // force l'atomicité même si l'analyse l'aurait jugée locale
```

`Shared::local` est **vérifié** : si le handle atteint une frontière de thread (spawn, Thread, extern, global), c'est une erreur, pas une promotion silencieuse. L'analyse par défaut reste, mais l'utilisateur peut la contredire dans les deux sens, et la contradiction est un diagnostic.

**Réflexion.** C'est le même patron que M-13 (tier) : l'inférence pour le confort, une annotation vérifiée pour le contrôle. La différence est que l'atomicité est une propriété du **handle**, pas de la classe : `Shared::local` sur un handle suffit à fixer le coût de ce handle, et l'analyse n'a plus à choisir pour la classe entière.

**Effort** : S · **Breaking** : non.

---

### X-02 — La reconnaissance du move d'arguments est répartie sur deux pilotes dépendants de la forme

**État actuel.** `transitions.md:197-211`. Quand un constructeur est **splicé** (`ctor_inline` : une suite de `self.field = rhs`), chaque champ devient un `Assign` à un lvalue `Field`, que le collecteur de moves reconnaît (`apply_store_consume`). Quand il ne l'est pas (un `if`, une boucle), l'allocation survit avec ses arguments et c'est `allocation_ctor_args` qui décide (`apply_alloc_consume`). Les deux pilotes sont **complémentaires** — chacun voit une forme que l'autre ne voit pas — et le code de `moved_out.rs:444-463` porte un test (`ctor_arg_tests`) qui échoue si le sample est un jour splicé et ne couvre plus la règle.

**Pourquoi c'est un problème (fragilité, pas divergence constatée).** Je n'ai pas trouvé de cas où les deux pilotes donnent des verdicts différents : la doc les présente comme complémentaires et le test de non-vacuité garde le sample. Le risque est structurel : une **transformation d'optimisation** décide quelle forme arrive au collecteur, donc quel pilote s'applique. Si `ctor_inline` gagne ou perd un jour un cas, la couverture change, et seule la garde existante le signale. La note « Unverified » (`transitions.md:250-253`) porte d'ailleurs sur l'exclusion d'une classe dérivée et d'une projection, pas sur le move lui-même.

**Cible proposée.** Le fait (`allocation_ctor_args`) est **estampillé avant** `ctor_inline`, sur l'allocation et le constructeur d'origine ; les deux pilotes lisent le même fait. La transformation peut ensuite réécrire la forme comme elle veut : la reconnaissance du move ne dépend plus de ce qui reste après splicing.

**Réflexion.** C'est l'application de la règle « sema décide, codegen transcrit » à l'intérieur de sema : un pass de transformation ne doit pas décider d'un fait qu'un autre pass lit. La règle générale : les faits d'ownership sont calculés **avant** les transformations de forme, ou copiés sur un nœud stable (l'allocation), jamais lus sur une forme produite par une optimisation.

**Vérifié : code** (`moved_out.rs`, `transitions.md`) — **pas de divergence reproduite** ; le constat est classé fragilité. **Effort** : S · **Breaking** : non.

---

### X-03 — Quatre systèmes de nettoyage, quatre portées

**État actuel.**

| Mécanisme | Portée | Quand il court | Exemple |
|---|---|---|---|
| destructeur de champ / d'objet | fin de vie de l'objet | scope exit, dec=0, rewind d'arène | `drop()` de classe, dtor synthétisé |
| `defer` | **bloc** qui l'enregistre | à la sortie du bloc (return, throw, break, continue, fall-through) | `defer r.close();` |
| `finally` | **construction `try`** | à toute sortie du `try` (retour, catch, rethrow) | `try { … } finally { … }` |
| `try (r : T = init) { … }` | bloc `try` | `close()` en ordre inverse | ressource `Closeable` |
| rewind d'arène | frame / itération de boucle | à la fin de la frame ou du tour | allocations `ArenaAlloc` |

Ces mécanismes se composent, mais leurs ordres relatifs sont documentés par paragraphes (`error-handling.md:470-487`, `memory.md:477-507`) et ne sont pas évidents : `defer` d'abord, puis `finally` ; destructeur après le `defer` écrit sous la déclaration ; dtor d'arène au rewind (tard).

**Pourquoi c'est un problème.** Quatre façons de dire « nettoie » et quatre portées différentes, c'est beaucoup pour une seule question. Un utilisateur doit choisir entre `defer` (bloc), `finally` (try), `try-with-resources` (Closeable), et le destructeur (objet). La règle « `defer` dans une boucle tourne à chaque itération » surprend ; « le destructeur d'arène tourne à la fin de la fonction » surprend aussi.

**Cible proposée.** Garder les quatre (ils répondent à des besoins distincts), mais **un seul tableau de priorité** dans la doc, et deux ajouts :

- `drop x;` pour le point de destruction explicite.
- `arena { … }` (M-13) pour la portée d'arène explicite.

Et une règle unique : **à la sortie d'une portée, l'ordre est LIFO sur tous les enregistrements** (defers, finally, destructeurs, closes), ce qui est déjà vrai en grande partie mais dispersé.

**Réflexion.** On ne peut pas réduire à un seul mécanisme : `defer` est une instruction, `finally` est une clause, `try-with-resources` est un sucre sur `Closeable`, le destructeur est une propriété de type. Mais on peut réduire à **une seule règle d'ordre** et une seule page.

**Effort** : M · **Breaking** : non.

---

### X-04 — Politique d'OOM différente par tier

**État actuel.** `memory.md:553-560` et `shared-refcount.md:86` :

| Allocation | Échec |
|---|---|
| objet / `Shared<T>` | abort du processus |
| arène | le runtime peut lever `IllegalStateException`, mais le check émis termine le processus d'abord |
| buffer de chaîne | retourne un sentinel null et lève `IllegalStateException` via le marshalling ; « depends on the lowering, not uniform » |
| stack | jamais d'échec (la frame est déjà là) |

**Pourquoi c'est un problème.** La même question (« que se passe-t-il si la mémoire manque ? ») a trois réponses selon le tier, et l'une est explicitement non uniforme. Un programme ne peut pas être écrit pour gérer l'OOM de façon portable.

**Cible proposée.** Une seule politique, documentée et appliquée : **abort** pour toutes les allocations, comme `Box::new`/`Rc::new` en Rust. L'OOM est un état irrécupérable ; une exception rattrapable donne l'illusion d'un contrôle que le runtime n'a pas. Si l'on veut une variante rattrapable, elle doit être un type explicite (`tryNew`), pas une différence de tier.

**Réflexion.** L'abort est déjà le choix majoritaire ; l'uniformiser supprime les branches `IllegalStateException` du marshalling et simplifie la doc. Le cas « buffer de chaîne retourne null » doit être converti en abort, ou en `Nullable` explicite — pas un mélange.

**Effort** : S · **Breaking** : non.

---

### X-05 — `Shared` publié par un global : une hypothèse latente, pas une non-sûreté atteignable

**État actuel — corrigé après vérification.** `shared.md:745-750` et `refcount-and-transitions.md:228-233` documentent que l'analyse d'atomicité ne lit pas les variables globales, et conseillent de ne pas y publier un `Shared<T>`.

En vérifiant la surface, cette mise en garde est **aujourd'hui inatteignable** : Axle n'a pas de global mutable. Un `static` de classe est une constante `E0720` (initialiseur littéral seulement), et un `static` ne peut pas porter `share new C()` :

```axle
class Holder { pub static G : Shared<C> = share new C(); }   // E0720 (gl2)
```

Il n'existe donc aucun chemin source qui range un `Shared<T>` dans un global. Le trou est **latent** : il deviendra réel le jour où un global mutable existera (`§38` du ledger : un `static` est une constante, pas du stockage). La doc doit le dire comme une hypothèse, pas comme un piège que l'utilisateur peut déclencher.

**Pourquoi c'est un problème (quand même).** La correction `Free`/escape montre que la doctrine « une analyse qui ne peut pas décider vote le côté sûr » n'est pas tenue partout. Ici l'analyse vote `Plain` (non atomique) sur une forme qu'elle ne voit pas, et la consigne « ne faites pas ça » est le seul garde-fou. Le bon geste n'est pas une correction immédiate, c'est une **assertion de latence** : le jour où un global mutable est introduit, l'analyse doit lire la table des globals ou refuser la publication.

**Cible proposée.** Ne pas toucher l'analyse maintenant. Inscrire l'hypothèse dans `reference.md` (§0.06, « hypothèses latentes, saines aujourd'hui ») avec le déclencheur : *le jour où un global mutable existe, l'analyse d'atomicité doit le lire*. Et si un global mutable arrive, `Shared::atomic` (X-01) devient obligatoire sur la forme publiée.

**Réflexion.** J'avais classé ce constat `S1` et « non-sûreté » ; la vérification le requalifie en **hypothèse latente** (S3). C'est une leçon de méthode : une doc qui décrit un risque doit dire si la surface permet de l'exprimer. Une mise en garde contre un programme impossible est de la documentation morte.

**Vérifié : exécution** (gl1 → E0720) + **code** (`thread_locality/seed.rs` : seeds `spawn` + `extern`, aucun global). **Effort** : S · **Breaking** : non · **Priorité** : S3 (à inscrire, pas à corriger).

---

### X-06 — Élision `refcount_pair_is_net_zero` : ajouter une lecture change les ops émises

**État actuel.** `shared-refcount.md:116` : un binding `Shared<T>` qui alias un binding déclaré plus tôt, n'est jamais réassigné, et est lu **exactement une fois comme receiver de projection**, est estampillé `refcount_pair_is_net_zero` ; les deux moitiés (inc + dec) sont supprimées. C'est un « throwaway name » (`let alias = cur; … alias.value`) qui devient une lecture simple.

**Pourquoi c'est un problème.** Une opération de refcount disparaît ou apparaît selon le **nombre de lectures** d'un alias. Ajouter un `println(alias.n)` plus loin (une lecture de plus) rétablit la paire. La sémantique est correcte dans les deux cas, mais le coût dépend d'une modification anodine, et le profil change.

**Cible proposée.** Garder l'élision (elle est sûre et utile), mais **ne pas la rendre dépendante d'une lecture future** : l'élision doit être une décision locale à la déclaration (`let alias = cur;` avec un usage unique dans la portée), pas une propriété globale du binding. Si un second usage apparaît, le compilateur peut conserver l'élision et émettre l'inc au second usage, plutôt que de restaurer la paire entière.

**Réflexion.** C'est un cas d'optimisation qui n'a pas besoin d'être déterministe au bit près, mais qui ne devrait pas changer la **forme** du code émis pour un alias. Le vrai contrat est : « un alias non échappé coûte zéro dans le cas courant » — pas « le nombre d'ops dépend du nombre de lectures ».

**Effort** : M · **Breaking** : non.

---

## 4. Cohérence syntaxique générale

Les constats ci-dessous recoupent le PDF ; chacun est vérifié dans le dépôt et assorti d'une cible. Les identifiants `S-` sont locaux à ce document.

### S-01 — `==` convertit, `===` n'est pas l'identité, et les agrégats sont refusés

**État actuel.** `tour.md:487-517`, `conventions.md:378-381`, `expressions-and-control-flow.md:25-40` :

| Récepteur | `==` | `===` | Autre |
|---|---|---|---|
| `enum` | compare le tag | — | — |
| `string` | contenu | contenu | `.equals()` |
| `class` | **adresse** | adresse | `.equals()` si `@derive(Eq)` |
| `struct` / tuple / `T[N]` / SIMD | **E0761 refusé** | E0761 | — |
| `T \| null` | compare direct, `null != v` est vrai | — | — |

Cinq régimes, deux opérateurs, plus `equals()`. `===` n'est pas « identité référentielle » : sur une `string` il compare le contenu, comme `==` ; sur un objet il compare l'adresse, comme `==`. Il n'apporte donc rien pour ces deux cas, et son seul effet est de refuser le widening (`i32 === i64` → E0772).

**Pourquoi c'est un problème.** Le développeur doit retenir une matrice de cinq lignes pour l'opérateur le plus utilisé du langage. `if (a == b)` sur une classe ne veut pas dire « même valeur », et sur un struct ne compile pas ; `@derive(Eq)` + `.equals()` est un troisième chemin. C'est exactement le « cinq régimes pour un opérateur » du PDF (I‑01).

**Cible proposée.** **Une égalité structurelle, une identité référentielle explicite.**

```axle
if (a == b) { … }        // même valeur : struct champ à champ, enum tag+payload,
                         // class : contenu si @derive(Eq), sinon erreur de compilation
if (a is b) { … }        // identité référentielle (même objet), classes/handles seulement
```

- `==` : même type statique, **aucune conversion** (S-02), structurel pour `struct`/`enum`, et pour une classe : soit `@derive(Eq)` (le compilateur appelle `equals`), soit une erreur qui dit « compare l'identité avec `is`, ou ajoute `@derive(Eq)` ».
- `is` : identité de référence, uniquement pour les types pointeur (class, `Shared`, `T | null`).
- Supprimer `===`. Il ne reste qu'un opérateur d'égalité, et `is` dit ce qu'il fait (le mot est déjà un opérateur de test de type, ce qui est cohérent : « est-ce cet objet »).
- `.equals()` reste l'API de classe, mais `==` l'appelle ; on n'a plus à choisir.

**Réflexion.** `@derive(Eq)` sur une classe est nécessaire parce qu'une classe a une identité : deux objets distincts avec les mêmes champs ne sont pas égaux. Le défaut `==` = `is` serait plus simple, mais il rendrait `if (a == b)` silencieusement faux pour deux objets « égaux » — le piège de Java. Mieux vaut exiger `@derive(Eq)` et refuser sinon, avec un hint. C'est un coût de migration (chaque `==` de classe sans derive devient une erreur), mais c'est un coût qui **révèle** des comparaisons ambiguës.

**Effort** : M · **Breaking** : oui · **Priorité** : P1.

---

### S-02 — `==` convertit silencieusement

**État actuel.** `tour.md:492` : « `==` converts operands (widening, nullable payloads) ». Donc `if (n == m)` avec `n : i64` et `m : i32` compile, et compare après widening. Le langage refuse pourtant le mélange signed/unsigned dans l'arithmétique (E0037) et exige un cast explicite (`tour.md:192-210`).

**Pourquoi c'est un problème.** C'est le comportement historique de JavaScript et PHP, unanimement considéré comme un piège : l'égalité dépend d'une conversion que le lecteur doit reconstruire. L'argument d'ergonomie (« le littéral s'adapte ») ne tient pas : `n == 0` sur un `i64` a besoin du littéral, pas d'une conversion de valeur. La cohérence avec l'arithmétique exige la même discipline.

**Cible proposée.** `==` exige le **même type statique** ; seuls les littéraux s'adaptent (ils n'ont pas de type propre).

```axle
if (n == m) { … }           // E0772 : i64 and i32 are different types
if (n == (m as i64)) { … }  // conversion écrite
if (n == 0) { … }           // le littéral 0 s'adapte : ok
```

C'est exactement la règle de `===` aujourd'hui, appliquée à l'opérateur unique de S-01.

**Réflexion.** La règle « le littéral s'adapte » est importante : sans elle, `n == 0` demanderait `0 as i64` partout. Elle est déjà implémentée pour `===` (`tour.md:506-511`). Il suffit de la déplacer sur `==`.

**Effort** : S · **Breaking** : oui · **Priorité** : P1.

---

### S-03 — Division flottante par zéro : abort, anti‑IEEE

**État actuel.** `tour.md:560-564` et `types.md:206-209` : un diviseur littéral nul est E0019 ; un diviseur nul connu à l'exécution **aborte** le processus, pour `int /` **et** pour `float /`. Or la doc décrit `f32`/`f64` comme « IEEE‑754 floats » (`tour.md:185`) et le filtrage numérique courant (`1/x`, inversions de matrices, pondérations) devient un terrain d'aborts.

**Pourquoi c'est un problème.** IEEE‑754 définit précisément `x / 0.0` = ±Inf, `0.0 / 0.0` = NaN. Un langage qui se dit IEEE et qui abort sur un cas défini par la norme force chaque division flottante à être gardée, ce qui détruit la vectorisation et la lisibilité du code numérique. Le PDF (I‑03) le classe `S1` : c'est une rupture de contrat, pas un détail.

**Cible proposée.** **L'abort reste pour les entiers ; IEEE pour les flottants.**

```axle
let q : i32 = a / 0;      // E0019 (littéral) ; runtime 0 → abort, documenté
let w : f64 = x / 0.0;    // IEEE : +Inf / -Inf / NaN, pas d'abort
```

La règle « pas d'Inf/NaN producteur » devient « pas d'Inf/NaN **depuis les entiers** ». Le mode `@float(strict)` (annotations) s'applique naturellement aux flottants.

**Réflexion.** Si l'on veut un contrôle explicite, ajouter `x.checkedDiv(y)` qui abort/throw, et garder `/` IEEE. Le contraire (abort par défaut, `ieeeDiv` opt-in) inverse la convention de tous les langages à flottants et n'est pas défendable.

**Effort** : S · **Breaking** : oui · **Priorité** : P1.

---

### S-04 — Parenthèses optionnelles partout, et un `for` C-style non documenté

**État actuel.** Le parseur accepte deux orthographes pour presque chaque tête de contrôle :

| Forme | Les deux marchent | Preuve |
|---|---|---|
| `if` | `if (cond) {` et `if cond {` | `statements/if_stmt.rs:15` |
| `while` | `while (cond)` et `while cond` | `statements/loops.rs:249-250` |
| `do‑while` | idem | `loops.rs:276-277` |
| `match` | `match (x)` et `match x` | `statements/match_stmt.rs:25` |
| `for` | `for (i of xs)` et `for i of xs` | `loops.rs:19-44` |
| `for` C-style | `for (i = 0; i < 10; i = i + 1)` et sans parenthèses | `loops.rs:34, 124` |

Le tour utilisateur ne montre **jamais** le `for` C-style, ni la forme sans parenthèses, ni le motif typé `for (i64 x of nums)`. Ce sont des orthographes supportées mais invisibles : un débutant les découvre par hasard, et une revue de code voit deux styles sans règle.

**Le `for` C-style est à moitié cassé — vérifié à l'exécution.** La forme idiomatique `for (let i = 0; …)` se parse mais le binding est **immuable**, donc le pas `i = i + 1` échoue avec **E0004** (`c3`). `for (mut i = 0; …)` et `for (i32 i = 0; …)` sont des erreurs de parse. La seule forme utilisable déclare la variable **avant** la boucle :

```axle
let mut i = 0;
for (i = 0; i < 3; i = i + 1) { … }    // c3b : compile et s'exécute
```

C'est une syntaxe qui existe, que la doc ne montre pas, et dont la forme naturelle ne marche pas.

**Pourquoi c'est un problème.** C'est le I‑04 du PDF appliqué aux têtes de contrôle : « toute opération qui admet deux syntaxes en produira quatre dans une équipe ». Le formateur **normalise** (vérifié : `axle fmt` réécrit `if cond` en `if (cond)` et `for i of` en `for (i of)`), donc l'équipe converge — mais le langage accepte les deux, la doc et les exemples divergent, et le `for` C-style est un doublon de `while` + `init` qui, en plus, ne permet pas de déclarer sa variable de boucle.

**Cible proposée.** **Une seule orthographe, choisie et appliquée au parseur.**

```axle
if cond { … }
while cond { … }
do { … } while cond;
match x { … }
for (i of xs) { … }          // le `for…of` garde ses parenthèses, c'est sa forme
```

- Refuser la forme sans parenthèses pour `for…of` (elle est déjà la forme documentée).
- **Retirer le `for` C-style de la surface** : `for (i = 0; i < n; i = i + 1) { … }` s'écrit `let mut i = 0; while (i < n) { …; i = i + 1; }`. Si l'on veut le garder, il doit accepter `for (let mut i = 0; …)` et être documenté — mais alors il faut justifier trois clauses contre un `while`.
- Le motif typé `for (i64 x of nums)` est redondant avec l'inférence ; s'il est nécessaire pour un cas de généricité, le documenter.

**Réflexion.** Le choix « avec ou sans parenthèses » n'est pas neutre : sans parenthèses, `if x { }` entre en conflit avec le littéral de struct `P { … }`, ce que la doc résout par la position (`classes-and-structs.md:170-180`). Avec parenthèses, la règle est inutile. La cohérence penche pour **parenthèses obligatoires** sur `if`/`while`/`for…of`, et **aucune** sur `match` (déjà documenté sans). Un seul style, une seule règle.

**Effort** : S · **Breaking** : oui (code existant avec l'autre forme) · **Priorité** : P2.

---

### S-05 — `:` a sept rôles, deux conventions d'espacement

**État actuel.** `declarations.md:7-17`, `tour.md:610-625`, `annotations.md` :

| Rôle | Exemple |
|---|---|
| annotation de variable | `let x : T` |
| type de retour | `fn f() : i32` |
| base de classe / traits | `class A : B, T` |
| backing d'enum | `enum E : i8` |
| borne générique | `<T : Trait>` |
| annotation de catch | `catch e : Type` |
| label de tuple | `(w: i32, h: i32)` |

Et deux espacements : `x : T` (espace avant et après) pour les params/champs, `(w: i32)` (pas d'espace avant) pour les labels de tuple, `@vectorize(width: 4)` (pas d'espace avant) pour les annotations nommées, `@link(symbol = "write")` (égal) pour l'FFI.

**Pourquoi c'est un problème.** Sept rôles n'est pas fatal en soi (beaucoup de langages partagent `:`) ; deux espacements pour le même glyphe dans le même fichier, si. Le PDF (I‑04) propose de réserver `:` aux annotations et d'utiliser `->` pour le retour. C'est la bonne direction : `fn f() -> i32` sépare visiblement « ce que je reçois » de « ce que je rends », et `:` reste un marqueur d'annotation.

**Cible proposée.**

```axle
fn add(a : i32, b : i32) -> i32 { … }       // retour avec ->
class Sprite : Node, Renderable { … }       // supertypes : (inchangé)
enum Level : i8 { … }                       // backing : (inchangé)
struct P { x : i32, y : i32 }               // champs : (inchangé)
let size : (w : i32, h : i32) = …;          // labels : espace après le nom, comme les champs
catch e : IOException { … }                 // catch : (inchangé)
```

Et **une seule règle d'espacement** : `nom : Type` partout (espace avant et après), y compris dans les labels de tuple et les annotations nommées. Le formateur applique.

**Réflexion.** `->` pour le retour est un changement de surface important mais mécanique (le parseur imprime déjà `: i32` ; le formateur et les samples suivent). Il a un bénéfice réel : dans `fn f(x : T) : U ! E`, le second `:` est ambigu au premier regard ; `->` dit « retourne ». C'est aussi ce que font Rust, Swift, Kotlin, TypeScript (pour les types de fonction) — l'argument d'apprentissage joue pour.

**Effort** : M · **Breaking** : oui · **Priorité** : P2.

---

### S-07 — La liste de supertypes a trois sémantiques

**État actuel.** `tour.md:120-146`, `declarations.md` : après `:`, le premier élément est la classe de base, les suivants sont des traits ; pour un `enum`, le premier est le type de backing ; pour une `exception`, le premier est la classe de base. Le lecteur doit connaître le mot-clé de déclaration pour interpréter la liste.

```axle
class Sprite : Node, Renderable, Serialisable { … }   // Node = base, le reste = traits
enum Level : i8, Area { … }                          // i8 = backing, le reste = traits
exception ConfigError : AppError { … }               // AppError = base
```

**Pourquoi c'est un problème.** Une même position syntaxique change de nature selon le mot-clé : le PDF (I‑06) le classe `S2`. Un outil (formateur, LSP, refactoring) doit connaître la déclaration pour lire la liste ; un humain aussi.

**Cible proposée.** **Donner un emplacement propre au backing d'enum.**

```axle
enum Level(i8) : Area { … }          // backing dans les parenthèses du nom
class Sprite : Node, Renderable { … } // une seule sémantique pour `:`
exception ConfigError : AppError { … } // (inchangé)
```

`enum Level(i8)` se lit comme une construction paramétrée ; le `:` ne contient plus que des supertypes (au plus une classe de base, le reste des traits). C'est aussi plus proche du modèle Scala/Swift pour le backing.

**Réflexion.** L'alternative `enum Level { backing : i8; … }` est plus verbeuse et mélange la déclaration de type avec le corps. `enum Level(i8)` est le meilleur compromis. Si le changement est trop coûteux, la variante minimale est de garder `enum Level : i8` mais d'**interdire** de mélanger backing et traits dans la même liste (`enum Level : i8, Area` deviendrait une erreur, avec `impl Level : Area { … }` comme remplacement). Cela supprime l'ambiguïté de position sans changer la grammaire.

**Effort** : S · **Breaking** : oui · **Priorité** : P2.

---

### S-08 — `throw X(…)` mais `new X(…)` interdit hors throw

**État actuel.** `error-handling.md:305-321` : en position `throw`, une call sur un type d'exception **construit et lance** en un pas ; `throw new X()` est signalé comme redondant. Ailleurs, `new X(…)` est la seule construction. Donc la même classe a deux grammaires de construction selon la position d'usage.

```axle
let c = new Config("x");           // classe : new obligatoire
throw NotFound(path);              // exception : new interdit
throw new NotFound(path);          // E0001 « redundant `new` in throw position — write `throw NF(...)` »
```

Le message exact a été vérifié à l'exécution (`r3`).

**Pourquoi c'est un problème.** Le PDF (I‑07) : deux protocoles d'instanciation pour des corps identiques ; tout lecteur venu de Java/C#/TS désapprend. Le compilateur doit défendre une règle de moins.

**Cible proposée.** **Une seule grammaire : `new`.** `throw new NotFound(path)` est la forme canonique ; `throw NotFound(path)` reste accepté comme sucre, mais `new` est recommandé et documenté. Ou l'inverse : supprimer `new` pour les exceptions et l'autoriser pour les classes — mais ce serait deux règles encore.

Meilleure option : `throw` **prend une valeur**, pas une call :

```axle
let e = new NotFound(path);
throw e;                            // toujours
throw new NotFound(path);           // sucre accepté
```

Ainsi `throw X(…)` n'est plus une construction spéciale, c'est une construction ordinaire dont le résultat est lancé. La grammaire de `throw` est « throw <expression> », point.

**Réflexion.** La forme `throw NotFound(path)` est agréable et très lisible ; la garder comme sucre ne coûte rien. Le problème n'est pas le sucre, c'est l'**interdiction** de `new`. Retirer `throw new X()` de la liste des erreurs suffit à rendre le langage cohérent ; ajouter la préférence dans la doc est un deuxième pas.

**Effort** : S · **Breaking** : oui · **Priorité** : P2.

---

### S-10 — `const`, défaut de struct, défaut de classe : trois évaluateurs constants

**État actuel.** `declarations.md:186-214`, `types.md` / `classes-and-structs.md:170-190` :

- `const NAME : T = v;` : littéral, éventuellement négé ; tout le reste est **E0720** ;
- défaut de **struct** : littéral, opérateurs sur littéraux, `::` chemin (`Mode::On`), et littéral d'un autre struct construit de ceux-là ;
- défaut de **classe** : non restreint (parce qu'il est préfixé à chaque constructeur) ;
- `static` field : littéral, éventuellement négé (E0720).

Trois niveaux d'expression différents pour la même notion de constante, plus un cas « optionnellement négé » qui existe parce que l'évaluateur refuse les opérateurs unaires.

**Pourquoi c'est un problème.** `const MAX = 2 * 8;` est refusé (E0720) alors que `struct Grid { size : i32 = 2 * 8; }` est accepté. Le PDF (I‑09) propose un évaluateur unique : littéraux, opérateurs purs sur constantes, chemins `::`. Cela supprime le cas « négation seule » et aligne les trois sites.

**Cible proposée.**

```axle
const MAX : i32 = 1000;
const PAGE : i32 = 2 * 8;               // accepté
const NEG : i32 = 0 - 5;                // plus de cas spécial « -5 »
struct Grid { size : i32 = PAGE; }      // accepté (chemin const)
class Buf { cap : i32 = MAX; }          // accepté
```

Un évaluateur unique (`hir_builder/int_eval`) partagé par `const`, `static`, les défauts de struct et de classe.

**Réflexion.** Le seul cas délicat est le défaut de struct, qui est abaissé **au site du littéral** et non à la déclaration (parce qu'il lit la portée du site). Un évaluateur unique ne change pas ce point : il évalue une expression **fermée** (constante), donc la portée n'a pas d'importance. C'est ce qui rend l'unification possible.

**Effort** : S · **Breaking** : non (additif ; la négation reste acceptée).

---

### S-11 — `if` est une instruction, `match` et `?:` sont des expressions

**État actuel.** `tour.md:497-504` : « `cond ? a : b` is the conditional expression … an `if` is a statement, so there is no `let x = if …` form ». `match` est une expression (`tour.md:410-421`).

**Pourquoi c'est un problème.** Deux constructions de choix voisines ont des statuts opposés. Le `?:` imbriqué devient vite illisible ; le `match` sur un booléen est un détour. Le PDF (I‑10) : toutes les langues citées en miroir (Rust, Kotlin, Swift) font l'inverse.

**Cible proposée.** `if` devient une expression, comme `match` :

```axle
let level : i32 = if (lum > 0.5) { 7 } else { 3 };
let (tint, shade) = if (fuse >= 0) { ("charged", "gold") } else { ("plain", "green") };
```

Les deux branches doivent produire un type commun (ou `Never`), sinon erreur de typage. `?:` reste comme raccourci, ou disparaît si l'on veut une seule forme de choix.

**Réflexion.** Un `if` expression exige que **toutes** les branches produisent une valeur, donc un `if` sans `else` reste une instruction (type `void`) et ne peut pas être utilisé en valeur. C'est la règle de Rust ; elle est simple. Il faut aussi décider du `;` : `let x = if cond { 1 } else { 2 };` — le `;` termine la déclaration, pas le `if`.

**Effort** : M · **Breaking** : non (extension) · **Priorité** : P1.

---

### S-12 — `for…of` refuse string et range en variable

**État actuel — corrigé après vérification.** `tour.md:394-403`, `expressions-and-control-flow.md:120-145` :

- une **string** n'est pas itérable (E0517) : `for (c of s)` refusé, il faut `for (i of 0..s.length) { let c = s[i]; }` (`c1`, vérifié) ;
- un **range stocké** dans une variable, un champ ou le résultat d'un appel est refusé (E0517) : il faut l'écrire dans l'en-tête (`for (i of 0..n)`) (`c2`, vérifié) ;
- `T | null` est refusé (E0517).

**Correction** : j'avais répété du PDF qu'un « itérateur typé » était refusé. C'est faux : une classe qui déclare `hasNext`/`next`, avec ou sans `: Iterator<T>`, est itérable et la boucle s'exécute (`z3`, `z4` : exit 0). Le protocole fonctionne ; il n'est pas un refus.

Pourtant, « ranges are first-class values » (`tour.md:537`). Un range est une valeur, mais pas itérable s'il est nommé.

**Pourquoi c'est un problème.** Le PDF (I‑11) : deux refus là où le modèle de données promet l'inverse ; chaque page « Limits » en fait l'inventaire. Le cas `string` est le plus visible : `for (c of s)` est la boucle la plus naturelle, et elle est interdite.

**Cible proposée.** **Itérer tout ce qui est itérable, quel que soit le canal.**

```axle
for (c of s) { … }            // c : char (UTF-32, ordre des codepoints)
let r = 0..n;
for (i of r) { … }            // un range est une valeur, donc itérable
for (x of it) { … }           // tout type qui déclare le protocole (déjà supporté, z3/z4)
for (x of maybe) { … }        // `T | null` : zéro ou une itération (ou refus explicite, mais documenté)
```

Le seul refus qui reste défendable est `T | null` (ambiguïté « absent » vs « vide ») ; il doit alors être uniforme et documenté. L'évaluation du range est faite **une fois**, bornée, ce qui est déjà le cas.

**Réflexion.** L'itération sur `string` doit choisir : codepoints (`char`, O(n) avec décodage UTF‑8) ou octets. Le type `char` est UTF‑32 (`tour.md:187`) et `s.length` est en codepoints ; donc `for (c of s)` doit produire des `char` (codepoints), pas des octets. Pour les octets, `s.byteAt(i)` / une vue `byte[]` explicite.

**Effort** : S · **Breaking** : non (extension).

---

### S-13 — Pas de labels de boucle

**État actuel.** `tour.md:391-392` : « a `break` or `continue` applies to the innermost enclosing loop ». Sortir de deux boucles exige un drapeau booléen testé à chaque niveau, ou une factorisation en fonction.

**Pourquoi c'est un problème.** Le PDF (I‑12) : le coût du drapeau est réel (un état mutable, deux tests, un lecteur qui doit reconstituer l'intention). Les labels sont standard depuis Java (1995) et présents en Rust, Go, Kotlin.

**Cible proposée.** Labels optionnels, extension purement additive :

```axle
outer: for (r of rows) {
    for (c of r.cells) {
        if (c.id == needle) { break outer; }
    }
}
```

**Réflexion.** La grammaire est petite : un identifiant suivi de `:` devant `for` / `while` / `do`, et `break ID;` / `continue ID;`. Aucun impact sur le code existant. C'est un des rares constats `S` où la cible est immédiate.

**Effort** : S · **Breaking** : non · **Priorité** : P2 (facile).

---

### S-14 — Deux orthographes de chaîne littérale, toutes deux interpolantes

**État actuel.** `tour.md:235-246`, `types.md:80-112` : `"…"` et `` `…` `` lexent **le même token**, supportent tous deux `${…}`, et la seule différence est que le backtick traverse les nouvelles lignes. Deux orthographes pour un jeton, donc deux choix stylistiques sans valeur ajoutée.

**Pourquoi c'est un problème.** Le PDF (I‑13) : cela va contre l'attente formée ailleurs (Rust : backtick = brut, JS : template). Un backtick copié d'un shell avec un `$` nu est interprété comme interpolation Axle. Deux orthographes pour un même jeton multiplient les choix sans bénéfice.

**Cible proposée.** **Garder `"…"` comme unique littéral interpolé ; réserver le backtick au texte brut multi-ligne** (pas d'interpolation, pas d'échappement) : SQL, regex, longs textes.

```axle
println("hi ${name}");      // interpolé, unique
let sql = `SELECT id, name
           FROM users`;      // multi-ligne brut : ni ${} ni échappements
```

**Réflexion.** L'alternative — supprimer le backtick — laisse l'interpolation sans forme multi-ligne. Le backtick brut est utile et correspond à l'attente (Rust raw string, template literal JS sans interpolation). Le changement est breaking pour les backticks interpolés existants, mais le corpus est petit.

**Effort** : S · **Breaking** : oui · **Priorité** : P3.

---

### S-15 — Labels d'arguments figés, pas de valeurs par défaut

**État actuel.** `declarations.md:232-260` : un argument peut porter le nom du paramètre (`checker(size: 128, cells: 8, …)`), mais le label **annote une position** et ne déplace pas la valeur : `checker(cells: 1, size: 2)` est E0745. Pas de valeurs par défaut : `p2 : T2 = v` n'est pas lu (`declarations.md:276`). Les surcharges de constructeurs existent (`tour.md:92-116`), avec une ambiguïté de widening (E0774).

**Pourquoi c'est un problème.** Le PDF (I‑16) : le pire des deux mondes — écrire les labels et respecter l'ordre déclaratif. Le label perd la moitié de sa valeur (il ne permet pas de réordonner). Et l'absence de défauts oblige à des familles de noms (`appendI32`, `appendI64`) ou à des surcharges ambiguës.

**Cible proposée.** **Le label réordonne dès que tous les arguments sont labellisés ; les paramètres peuvent avoir un défaut.**

```axle
class Texture {
    pub px : i32;
    constructor(size : i32 = 128) { self.px = size; }
}
Texture::checker(cells: 8, a: orange, b: brown, size: 2);   // réordonné, légal
```

- Réordonner exige que **tous** les arguments soient labellisés (sinon ambiguïté d'ordre d'évaluation). L'évaluation reste en ordre **source**, chaque argument lié à un temporaire avant l'appel — c'est exactement l'argument que `declarations.md:245-254` donne pour refuser aujourd'hui ; il devient la solution.
- Défaut : une expression constante (`E0760` réutilisé), abaissée au site d'appel ou dans le constructeur.
- Les surcharges de constructeurs deviennent inutiles dans le cas « défaut » ; E0774 disparaît pour ce cas.

**Réflexion.** C'est un changement coûteux mais à fort gain d'ergonomie : les API de configuration (texte, HTTP, collections) sont faites de paramètres nommés avec défauts. En leur absence, la stdlib invente des surcharges et des familles de noms, ce qui est plus coûteux à maintenir que le mécanisme.

**Effort** : M · **Breaking** : partiel (additif pour les défauts ; le réordonnancement est une extension).

---

### S-16 — Pas d'ADT récursifs

**État actuel.** `.claude/docs/language/enums-and-matching.md:63-76` et `docs/src/language/enums.md:149-160` : un payload d'enum accepte scalaire, enum sans payload, string, objet possédé, `Shared<T>`/`Weak<T>`, `T[]`. Il **refuse** un enum qui porte lui-même un payload (E0001, `enum_payload_unsupported`), un struct, un tuple, un `T[N]`, un vecteur.

```axle
enum Expr {
    Num(f64),
    Add(Expr, Expr),     // E0001 — payload d'enum porteur
    Pair(Point),         // E0001 — payload struct
}
```

Impossible d'écrire un AST, un JSON, un arbre de décision — c'est-à-dire l'usage premier d'un `match` exhaustif. Il faut passer par `Shared<Inner>` et une classe, ce qui impose refcount, allocation, et une indirection à chaque nœud.

**Pourquoi c'est un problème.** Le PDF (I‑14) le classe `Critique`. Le langage vend `match` exhaustif comme vitrine, puis interdit la moitié des applications sans contournement coûteux. Un enum récursif est le cas d'école du typage algébrique.

**Cible proposée.** **Boxer automatiquement ce qui ne tient pas inline.**

```axle
enum Expr {
    Num(f64),
    Add(Expr, Expr),          // boxé par le compilateur : le variant porte un pointeur
    Pair(Point),              // struct admissible, inline si petite
    List(Expr[]),             // tableau dynamique boxé
}
```

- L'enum reste une **valeur** (tag + union) ; le variant qui contient un payload non-inline porte un **pointeur** vers le payload, comme `Shared` le fait déjà.
- Un marqueur `indirect` explicite peut être offert pour la récursion (modèle Swift `indirect`), mais il ne doit pas être nécessaire.
- Le teardown suit : `DropEnumPayload` libère le box du variant.

**Réflexion.** L'implémentation est un vrai chantier (layout, teardown, match sur payload boxé, FFI). Mais c'est le constat qui conditionne la crédibilité du `match` : sans lui, le langage ne peut pas modéliser son propre AST. Si le budget ne suit pas, une étape intermédiaire utile est d'autoriser `enum Expr { Add(Shared<Expr>, Shared<Expr>) }` explicitement (c'est déjà possible) et de le **documenter comme le patron ADT** — mais cela ne remplace pas le boxage automatique.

**Effort** : M · **Breaking** : extension · **Priorité** : P0 (crédibilité du langage).

---

### S-17 — `@derive` limité aux classes non génériques

**État actuel.** `tour.md:1450-1453` : `@derive` sur un `struct` ou un `enum` est refusé (E0012) ; sur une classe générique, non supporté ; sur une `exception`, refusé. `@derive(Eq, Ord, Hashable, ToString, Clone)` synthétise champ par champ pour une classe concrète.

**Pourquoi c'est un problème.** La valeur d'un type de données — un `struct Point`, un `enum Shape` — est précisément celle qu'on veut comparer, ordonner, hasher, afficher. Chaque page concernée renvoie à l'écriture manuelle des membres : le boilerplate que `@derive` existe pour tuer est préservé exactement sur les types qui en ont le plus besoin. Pour les classes génériques, la contrainte `T : Eq` existe déjà (E0601).

**Cible proposée.** Étendre `@derive` aux structs et enums (génération champ à champ, tag + payload pour les enums), et propager la contrainte aux classes génériques.

```axle
@derive(Eq, Ord, ToString)
struct Point { x : i32; y : i32; }

@derive(Eq)
enum Shape { Circle(i32), Rect(i32, i32) }
```

**Réflexion.** L'implémentation pour un enum doit décider de l'égalité par tag + payload (naturelle) et de l'ordre (ordre des variants puis payload). Pour `Hashable`, un enum doit hasher le tag et le payload. C'est mécanique et borné. Une exception reste exclue (elle n'implémente pas de trait, E0609) : c'est une règle de conception, pas une lacune.

**Effort** : S · **Breaking** : non (extension).

---

### S-18 — Quatre protocoles d'erreur pour un même hors-bornes

**État actuel.** `tour.md:1087-1093`, `conventions.md:218-249`, `error-handling.md:675-677` :

| Opération | Hors-bornes |
|---|---|
| `a[i]` | abort du processus (non rattrapable) |
| `get(i)` | `T \| null` |
| `set(i, v)` | `bool` |
| `removeAt(i)` | `IndexOutOfBoundsException` (checked) |

Et `replace` / `removeAt` / `substring` lèvent, `get` retourne null, `set` retourne false. Chaque appel exige de connaître le protocole du membre précis appelé.

**Pourquoi c'est un problème.** Le PDF (I‑17) : quatre canaux pour une même condition ; deux paragraphes de doc de conventions pour une règle qui n'est pas devinable. L'opérateur `a[i]` abort, mais `removeAt` lève : le même index hors-bornes a deux comportements selon l'orthographe.

**Cible proposée.** **Un canal par intention.**

```axle
let x = xs.get(10);              // lecture : T | null
let ok = xs.set(10, v);          // écriture : bool
let rm = xs.removeAt(10);        // retrait : T | null (plus d'exception)
let y = xs[10];                  // opérateur : abort (bug), documenté comme tel
let z = xs.at(10);               // lecture vérifiée : T ! IndexOutOfBoundsException
```

- Lecture : `T | null` (`get`).
- Écriture : `bool` (`set`).
- Retrait : `T | null` (`removeAt`).
- `a[i]` : abort — c'est un bug de programme, pas une condition récupérable, et c'est cohérent avec la division entière.
- `at(i)` : la version checked, pour les rares cas où l'on veut une exception.

**Réflexion.** Le changement de `removeAt` de `throw` à `T | null` est breaking pour la stdlib et les appelants, mais il supprime la seule exception « checked » que le langage force à traiter pour une opération de collection. La règle devient : **une absence est un nullable, un bug est un abort, une condition récupérable exceptionnelle est un `!`** — et chaque API choisit selon ce qu'elle *signifie*, pas selon le type de retour qui l'arrange.

**Effort** : M · **Breaking** : oui (stdlib) · **Priorité** : P1.

---

### S-19 — Protocole « valeur » du `catch`-expression

**État actuel.** `error-handling.md:349-371` : le handler de `expr catch e { … }` doit se terminer par une **instruction-valeur** du type gardé, écrite `value;` avec le point-virgule, ou sortir par `return` / `throw`. Un handler qui ne produit rien est E0001.

```axle
let cfg = parse(text) catch e {
    defaultConfig();      // la dernière expression, avec ;
};
let v = read(path) catch e { return fallback; };
```

**Pourquoi c'est un problème.** Le PDF (I‑18) : la subtilité (dernière instruction = expression + point-virgule) est asymétrique avec `try`/`catch` (les clauses peuvent retomber) et signalée par un code générique E0001 plutôt qu'un diagnostic dédié.

**Cible proposée.** Traiter le handler comme un **bloc-expression**, aligné sur les corps de `match` :

```axle
let cfg = parse(text) catch e { defaultConfig() };   // dernière expression = valeur, sans ;
let v = read(path) catch e { fallback };
```

Un code d'erreur dédié avec un hint montrant la forme attendue remplace E0001.

**Réflexion.** La forme actuelle est correcte mais surprenante : un `;` change le sens (instruction vs expression). Un bloc-expression qui suit la règle de `match` est plus simple. Le coût est faible (le parser sait déjà traiter les blocs de `match`).

**Effort** : S · **Breaking** : partiel · **Priorité** : P2.

---

### S-20 — `panicMsg` sans `Never`

**État actuel.** `error-handling.md:593-616` : `panicMsg` est typé `: void` ; « Axle has no diverging / `Never` type », donc il ne peut pas remplir un slot de valeur.

Repris de M‑18 : c'est un problème de typage qui affecte le narrowing et la composition. **Cible : `panic(msg) : Never` préimporté**, `panicMsg` alias déprécié.

**Effort** : S · **Breaking** : non.

---

### S-21 — Trois grammaires d'arguments d'annotation

**État actuel.** `annotations.md` :

```axle
@derive(Eq, ToString)         // positionnel
@vectorize(width: 4)          // nommé avec deux-points
@link(symbol = "write")       // nommé avec égal
```

Trois mini-grammaires pour le même rôle, documentées sur trois pages différentes (tour, SIMD, FFI).

**Pourquoi c'est un problème.** Le PDF (I‑26) : chaque auteur d'annotation doit choisir, et le lecteur doit reconnaître les trois. Ce n'est pas un bug, mais c'est de la surface non apprise.

**Cible proposée.** **Une forme nommée unique `key: value` ; le positionnel reste admis pour les annotations-ensembles (`@derive`).**

```axle
@derive(Eq, ToString)         // positionnel (ensemble)
@vectorize(width: 4)          // nommé
@link(symbol: "write")        // nommé, même ponctuation
```

Le lien FFI rejoint `@vectorize` avec la même écriture ; la page FFI est corrigée dans la même passe.

**Effort** : S · **Breaking** : non (les deux formes peuvent cohabiter une version).

---

### S-22 — `E0001` fourre-tout

**État actuel.** `types.md:288-305`, `enums-and-matching.md:190-200`, `error-handling.md` : `E0001` couvre « match non exhaustif ; bornes de range de natures mixtes ; payload struct/tableau/enum porteur ; garde non booléenne ; pattern null sur type non nullable ; handler catch sans valeur ni sortie ; downcast non prouvé ; conflits de déclaration divers ». Chercher `E0001` dans la doc ne mène à rien d'unique.

**Pourquoi c'est un problème.** Le PDF (I‑25) : les éditeurs ne peuvent pas associer un texte d'aide stable ; les équipes ne peuvent pas citer un diagnostic. `E0501-use-after-move` existe déjà dans le domaine ownership : le format est prouvé.

**Cible proposée.** **Un code par diagnostic, ou au minimum une catégorie + un nom stable.**

- Générer la page du catalogue depuis le compilateur (les codes sont dans `error/code.rs` et les messages dans `error/msg/*`), pour que la doc ne dérive pas.
- Réserver `E0001` aux refus sémantiques non classables, et déplacer les huit cas listés vers des codes dédiés.

**Réflexion.** C'est un travail mécanique mais à haute valeur de diagnostic : chaque code stable devient citable dans une revue, un test, un message d'éditeur. Le format `E0501-use-after-move` est le modèle.

**Effort** : M · **Breaking** : non (les codes changent, pas le programme).

---

### S-23 — Orthographes courtes de modules, résolues par unicité globale

**État actuel.** `tour.md:1352-1357` : `use std::math;` est accepté comme alias de `use std::numeric::math;` **tant que le dernier segment est unique dans la bibliothèque**. Un doublon est E0014.

**Pourquoi c'est un problème.** Le PDF (I‑24) : la validité d'un import dépend de l'état global de la stdlib ; une version ajoutant un module dont le dernier segment entre en collision casse le code utilisateur, sans qu'aucune ligne locale n'ait changé. C'est de la non-localité exactement là où le système de modules existe pour l'empêcher.

**Cible proposée.** **Supprimer les orthographes courtes** ; exiger le chemin entier (`use std::numeric::math;`). Rust et Go n'ont pas de raccourci de ce type.

**Effort** : S · **Breaking** : oui · **Priorité** : P2.

---

### S-24 — `type X = Y` n'est pas un alias transparent

**État actuel.** `.claude/docs/language/types.md:276-286` : un alias « gets its own `TypeId` and is a distinct type rather than a substitution for its target » ; codegen lui donne un corps d'un champ (struct wrapper). C'est un nouveau type nominal, pas un alias.

**Pourquoi c'est un problème.** Le mot `type` et le mot « alias » disent le contraire de ce que le langage fait. Un développeur écrit `type UserId = i64` et s'attend à passer un `UserId` partout où un `i64` est attendu (ou l'inverse) ; il obtient un type distinct et des conversions. C'est le genre d'écart qui produit des erreurs de conception (ou des contournements).

**Cible proposée.** **Choisir et nommer.**

- Soit un vrai alias : `type UserId = i64;` est une substitution transparente (aucun TypeId, aucun wrapper).
- Soit un type nominal : `newtype UserId = i64;` (ou `distinct type`), avec les conversions explicites.

Le second est souvent utile (unités, ids) ; le premier est ce que le mot promet. Les deux peuvent coexister, mais chacun doit dire ce qu'il est.

**Effort** : S · **Breaking** : oui · **Priorité** : P2.

---

### S-25 — Quatre niveaux pour le verbe « écrire »

**État actuel.** `prelude.toml:20-122`, `console.axle:83-112`, `io.axle:963-977` : `print` / `println` / `eprint` / `eprintln` sont des builtins préimportés ; `Console::print` / `Console::println` existent dans le runtime Axle ; `PrintWriter.print` / `PrintWriter.println` existent dans `std::io` ; `eprintln` apparaît dans `error-handling.md:297`.

**Pourquoi c'est un problème.** Le même verbe à quatre niveaux (builtin, `Console`, `PrintWriter`, `eprintln`) sans règle de choix. Un débutant ne sait pas lequel utiliser ; un lecteur doit savoir si `print` est une fonction, une méthode statique, ou un mot-clé.

**Cible proposée.** **Un seul point d'entrée documenté** pour le cas courant, et les autres rangés derrière un type :

```axle
println("hi");                       // builtin préimporté, cas courant
Console.errorln("boom");             // sortie d'erreur, nommée
let w = new PrintWriter(stream);     // flux
w.println("hi");
```

Supprimer `print` / `eprint` (garder `println` / `eprintln`) ou les documenter comme paires. La règle : un verbe, un niveau par intention (console vs flux), pas quatre.

**Effort** : S · **Breaking** : non.

---

### S-26 — `.length` propriété vs `size()` méthode

**État actuel.** `types.md:129` : `string` expose `.length` (codepoints) et `.byteLength` comme **propriétés** ; `ArrayList` expose `size()` comme **méthode** (`conventions.md:24-27` : « `size()` not `len` »). `conventions.md` dit « Stdlib follows mainstream OO conventions … every name maps to its expected shape (`size()` not `len`, `isEmpty()` not `is_empty`) ».

**Pourquoi c'est un problème.** La règle annoncée (« méthodes OO ») est contredite par `string.length`, qui est une propriété. Deux formes d'accès pour la même question. La justification est technique (`string.length` est une lecture de header, pas un appel), mais elle ne devrait pas fuir dans la syntaxe utilisateur — ou alors il faut la même pour les collections.

**Cible proposée.** Choisir une règle et l'appliquer :

- Option A : `s.length()` et `s.byteLength()` (méthodes), cohérent avec `size()`.
- Option B : `.length` propriété pour tout ce qui est une lecture de header (`string`, `T[]`, `T[N]`, `ArrayList`), et `size()` supprimé.
- Option C (recommandée) : `.length` propriété pour les types à longueur intrinsèque (`string`, `T[]`, `T[N]`), et `size()` pour les collections qui la calculent/ stockent différemment — mais alors le document doit dire pourquoi, et `ArrayList.size()` reste.

Le pire est l'état actuel : une règle annoncée et une exception non expliquée.

**Effort** : S · **Breaking** : non (dépend de l'option).

---

### S-27 — `char` UTF‑32, `string` UTF‑8, longueurs en deux unités, pas d'itération

**État actuel.** `tour.md:187` : `char` = « a single UTF‑32 code point » ; `string` = « immutable, UTF‑8, refcounted » ; `.length` = codepoints, `.byteLength` = octets (`types.md:129`) ; `for (c of s)` refusé (E0517) ; `s.charAt` / `s.charCodeAt` / `s.byteAt` existent.

**Pourquoi c'est un problème.** Le modèle est correct (UTF‑8 pour le stockage, codepoints pour l'API), mais il n'est pas exposé de façon cohérente : la longueur a deux unités, l'itération sur les caractères manque, et `charAt` (index de codepoint) est O(n) sur UTF‑8 sans que la doc le dise. Un développeur qui écrit `for (i of 0..s.length) { s[i] }` parcourt des codepoints avec un accès potentiellement quadratique.

**Cible proposée.**

```axle
for (c of s) { … }          // itération par codepoint (char), O(n) total
s.length                    // codepoints
s.byteLength                // octets
s.charAt(i)                 // codepoint à l'index i — documenté O(n)
s.byteAt(i)                 // octet à l'index i
let b : byte[] = s.bytes(); // vue d'octets explicite
```

Et documenter le coût de chaque accès (la doc actuelle ne dit pas que `charAt` est O(n)).

**Réflexion.** Le vrai choix de langage est : `string` est-elle indexable par codepoint (API naturelle, coût caché) ou par octet (API honnête, manipulation de texte pénible) ? Axle a choisi codepoint pour `.length` et `.charAt`, donc il doit assumer le coût et fournir `bytes()` pour l'autre usage.

**Effort** : M · **Breaking** : non.

---

### S-29 — `@derive(ToString)` + `.toString()`, `@derive(Eq)` + `.equals()`

**État actuel.** `tour.md:142-146` : `@derive(Eq, Ord, Hashable, ToString, Clone)` synthétise des implémentations ; `conventions.md:378-381` : `.equals(...)` reste disponible en plus de `==` ; `.toString()` existe pour les primitives.

**Pourquoi c'est un problème.** Trois noms pour l'égalité (`==`, `===`, `.equals`) et deux pour l'affichage (`"" + x`, `.toString()`). Le développeur doit choisir à chaque site, et le choix ne change pas la sémantique (sauf pour la classe, où `.equals` est le seul structurel).

**Cible proposée.** Aligner sur S‑01 : `==` structurel (via `@derive(Eq)`), `is` identité ; `.equals()` reste l'implémentation, mais n'est plus le point d'entrée recommandé. Pour l'affichage, `toString()` est le seul nom ; l'interpolation `${x}` l'appelle implicitement.

**Réflexion.** C'est moins un changement qu'une clarification de doc : la règle « `==` appelle `equals` quand il existe » supprime le choix.

**Effort** : S · **Breaking** : non.

---

### S-30 — `Thread` hors prelude, `Future` dedans, `malloc` est un mot-clé

**État actuel — corrigé après vérification.** `tour.md:1465` : `Thread` n'est pas un mot du prelude, il faut `use std::concurrent::Thread;` (vérifié : `f4` → E0002 « `Thread` is not in scope »). `Future<T>` est un type du langage (`tour.md:232`) et s'utilise sans import (`f3`). `malloc` n'est **pas** une fonction préimportée : c'est un **mot-clé du lexer** (`Token::Malloc`, `token.rs:112-113`), donc toujours visible, comme `free` (M‑12).

**Pourquoi c'est un problème.** Trois noms de la même famille (concurrence/mémoire) ont trois statuts : `Future` est un type construit par le langage, `Thread` est une classe stdlib qui exige un import, `malloc` est un mot-clé. L'utilisateur voit trois « magies » avec trois règles.

**Cible proposée.** Une règle : **les types construits par le langage sont dans le prelude** (`Future`, `Shared`, `Weak`, `Thread`), **les opérations de bibliothèque ne sont pas des mots-clés** (`malloc`/`free` sortent du vocabulaire, M‑12). Si `Thread` reste une classe stdlib, il doit être importé — mais alors `Future` et `Thread` ne peuvent pas être la même famille sans que l'un des deux change de statut.

**Vérifié : exécution** (f3, f4) + **code** (`Token::Malloc`). **Effort** : S · **Breaking** : oui (pour `Thread` / `malloc`).

---

## 5. API stdlib : les asymétries qui coûtent tous les jours

### A-01 — La même question a plusieurs formes d'appel

| Question | Formes aujourd'hui | Problème |
|---|---|---|
| longueur | `s.length` (propriété), `xs.size()` (méthode) | S-26 |
| affichage | `println(x)`, `${x}`, `x.toString()`, `f64ToString(x)` | S-25/S-29 |
| maths | `x.sqrt()` (méthode), `math::pi()` (fonction), `math::atan2(y, x)` (fonction) | justifié par « pas de constante associée à un type », mais `f64::PI` serait plus découvrable |
| égalité | `==`, `===`, `.equals()`, `@derive(Eq)` | S-01 |
| indexation | `a[i]`, `get(i)`, `at(i)`, `set(i, v)`, `removeAt(i)` | S-18 |
| itération | `for (i of 0..n)`, `for (v of xs)`, protocole `Iterator`, index `hasNext/next` | S-12 |
| allocation tableau | littéral, `new T[n]`, `T[N](v)`, `ArrayList` | — |
| concurrence | `spawn f()`, `async fn`, `Thread::run`, `Thread::create` + `.run()` | trois mints pour trois handles, deux mints pour `Thread` |

**Réflexion.** Une stdlib propre n'a pas besoin d'uniformité absolue (une propriété de header n'est pas une méthode de collection), mais elle doit suivre **une règle énonçable**. La règle proposée :

> Un nom qui lit un état stocké est une **propriété** (`.length`, `.byteLength`) ; un nom qui calcule ou peut échouer est une **méthode** (`size()`, `get()`). Un nom qui ne dépend d'aucun receiver est une **fonction libre** du module (`math::pi()`). Un nom qui construit est `new` ou `Type::new`.

Appliquer cette règle règle S‑26, S‑25, S‑29 et une partie de A‑01 sans débat.

---

### A-02 — `Thread::create` + `.run()` est un second mint

`Thread::run(f, args…)` démarre un thread ; `Thread::create(f, args…)` en crée un non démarré qu'on démarre avec `t.run()` (`tour.md:1278`). Vérifié à l'exécution (`y1`, `y2`) : les deux compilent et s'exécutent. Deux façons de faire la même chose, dont une seule est nécessaire (`run` peut être `create` + `t.start()` ou l'inverse). **Cible : un seul mint** `Thread::start(f, args…)`, et un `Thread::create` non démarré seulement si un cas d'usage le justifie (rare). Le nom `run` sur un handle déjà démarré est ambigu avec `Thread::run` statique.

**Nuance vérifiée** : `Thread::run` et `t.join()` déclarent `! IllegalStateException`, donc **le chemin heureux oblige à écrire `! IllegalStateException`** dans la fonction appelante (`y1`/`y2` sans ce `!` → E0005). Une exception checked sur l'usage normal d'un handle est du bruit : `join` devrait être infaillible sur un handle valide, ou le throw devrait être réservé au double-join.

**Vérifié : exécution** (y1, y2). **Effort** : S · **Breaking** : oui (stdlib).

---

### A-03 — `Future` consommé une fois, mais `await f1; await f2;` en instruction

`await` consomme un `Future<T>` (`tour.md:1229-1233`). En position d'instruction (`await f1;`), la valeur de retour est `void` pour un `Future<void>` mais un `Future<i32>` non consommé produit une valeur jetée. Le langage accepte `await f1; await f2;` (les exemples de `conventions.md:318-327` le font), mais rien ne dit si la valeur est perdue ou si c'est une erreur.

**Cible proposée.** `await` en position d'instruction sur un `Future<T>` non-`void` est une **erreur** (`E07xx : the result of `await` is discarded; bind it or use `_` explicitly`), ou un `_` explicite. Le handle reste consommé dans tous les cas.

**Effort** : S · **Breaking** : partiel.

---

### A-04 — `t.timeout(ms)` n'est pas awaitable, `await t.timeout(ms)` est une erreur de type

`tour.md:1280-1284` : `t.timeout(ms)` attend le handle avec une échéance et retourne la valeur directement, en lançant `TimeoutException`. `await t.timeout(ms)` est une erreur de type. C'est cohérent, mais le nom `timeout` suggère un handle (`Future`) attendable. Un développeur écrit naturellement `await t.timeout(1000)`.

**Cible proposée.** Renommer `t.awaitTimeout(ms)` ou `t.waitUntil(ms)` pour que le verbe dise « j'attends et je rends la valeur ». Ou accepter `await t.timeout(ms)` comme sucre (le double `await` étant une erreur, l'accepter ne casse rien).

**Effort** : S · **Breaking** : non.

---

### A-05 — `synchronized` sur un objet `Shared` : le verrou est l'identité, pas le type

`conventions.md:299-344` : `synchronized (lock) { … }` prend un objet dont l'identité clef le mutex runtime ; le motif courant est de verrouiller sur le `Shared<T>` qu'on mute. Mais rien dans le type ne dit qu'un objet est un verrou ; n'importe quel objet peut être passé, et deux objets différents protègent deux sections différentes. Le compilateur ne détecte pas les accès non synchronisés à un payload partagé (`shared.md:296-308`).

**Pourquoi c'est un problème.** La sécurité des données partagées repose sur une convention (« verrouille sur le même objet »), pas sur le type. Un `Shared<Cache>` muté sans `synchronized` compile et course. C'est assumé (pas de borrow checker, payload non synchronisé), mais l'API pourrait rendre le motif sûr plus facile.

**Cible proposée.** Un type `Mutex<T>` (ou `Locked<T>`) qui **possède** la donnée et dont l'accès n'est possible que dans un bloc :

```axle
let cache : Mutex<Cache> = Mutex::new(Cache());
synchronized (cache) {
    cache.value = cache.value + 1;    // seul accès possible à la donnée
}
```

Le `synchronized` sur un objet nu reste pour la compatibilité, mais le type `Mutex<T>` rend le motif canonique et vérifiable.

**Effort** : M · **Breaking** : non (extension).

---

## 6. Contrôle bas niveau : ce que la surface ne permet pas

### L-01 — Alignement > 16 non honoré ; `@align` absent

`tiers/overview.md:73-109` : `malloc`, le huge tier, le payload `Shared` et les tableaux sont alignés 16 octets au mieux ; une lane SIMD qui demande 32 est placée « all the same », et **le code émet une revendication d'alignement plafonnée à 16**. `@layout(packed)` existe (`annotations.md`), mais pas `@align(N)`.

**Pourquoi c'est un problème.** Un type qui exige une alignment native (SIMD 32/64, DMA, registres mémoire) ne peut pas l'obtenir. Le compilateur émet des accès unaligned, ce qui est correct mais lent sur certaines architectures, et ne peut pas servir d'API FFI qui exige un alignement. C'est une perte de contrôle bas niveau réelle.

**Cible proposée.**

```axle
@align(32)
struct Vec8 { … }

let v = new align(32) Vec8(…);     // allocation alignée, allocateur dédié
```

Avec un allocateur aligné (le runtime sait déjà le faire pour les chunks d'arène) et un `free` correspondant. Le plafond 16 disparaît pour les types qui le demandent explicitement.

**Effort** : M · **Breaking** : non.

---

### L-02 — `@layout(packed)` existe, mais pas de contrôle de layout hors `extern "C"`

`annotations.md` : `@layout(packed)` refuse le padding dans un `extern "C"` record. Hors FFI, l'ordre des champs et le padding sont décidés par le compilateur (descending field alignment, `ffi.md:245`). Un développeur ne peut pas garantir un layout pour un buffer binaire (parsing de fichier, protocole réseau) sans passer par `extern "C" struct`.

**Cible proposée.** `@layout(C)` / `@layout(packed)` utilisables sur tout `struct`, avec `sizeof<T>()` / `offsetof<T>(field)` en code sûr. Le layout C est déjà implémenté pour l'FFI ; il suffit de l'exposer.

**Effort** : S · **Breaking** : non.

---

### L-03 — Bornes non désactivables localement ; arithmétique de wrapping non choisissable

`types.md:230-234` : l'indexation est bornée à l'exécution quand sema ne prouve pas la borne ; l'élision est automatique quand la preuve existe. Il n'existe **aucun** moyen d'écrire « je sais que cet index est valide, ne teste pas » hors d'un `unsafe` (et `unsafe` ne concerne que les `ptr<T>`, pas les tableaux). De même, les entiers **wrappe** toujours (`tour.md:183-184`), et il n'y a pas d'opération checked sur `+`/`*` (seulement `narrowChecked`, `absChecked`).

**Pourquoi c'est un problème.** Un développeur qui a une preuve que l'analyse ne sait pas exprimer (index calculé par un invariant de protocole, boucle dont la borne vient d'un buffer) ne peut pas la donner au compilateur ; il paie le test. Inversement, il ne peut pas demander un `checked_add` pour un calcul où le wrap est un bug.

**Cible proposée.**

```axle
let v = xs[i]!;                 // ou `unchecked { xs[i] }` : borne assertée par le développeur
let s = a.checkedAdd(b)?;       // ou `a +? b : i32 | null`
```

Le premier doit rester **explicite et greppable** (comme `unsafe`), pas une option de compilation. Le second est une famille de méthodes sur les primitives (`checkedAdd`, `checkedMul`, `saturatingAdd`, `wrappingAdd`), avec `+` qui reste le wrapping par défaut (aujourd'hui) ou le checked par défaut (plus sûr, plus lent) — trancher.

**Réflexion.** Le choix « overflow wraps by default » est documenté comme un choix de langage (`tour.md:183`) ; il est cohérent avec C/Java. Le manque est l'**opt-in** checked, pas le défaut. Pour les bornes, l'opt-out est plus dangereux : il doit être aussi visible qu'`unsafe`.

**Effort** : M · **Breaking** : non.

---

### L-04 — Pas d'asm inline, pas de volatile, pas de barrières mémoire exposées

`philosophy.md:111-139` : `ptr<T>` est confiné ; les casts et déréférencements sont gatés par `unsafe`. Mais il n'y a ni `asm!`, ni accès volatile, ni barrière mémoire exposée (`AtomicI32` existe comme classe stdlib, ce qui couvre le cas courant). Pour un langage qui cible le système (runtime, threads, FFI bas niveau), c'est une limite.

**Cible proposée.** Une porte `unsafe` explicite :

```axle
unsafe {
    asm!("rdtsc", out("eax") lo, out("edx") hi);
    let x = volatileRead(p);
    fence(Acquire);
}
```

Ce n'est pas prioritaire pour un utilisateur applicatif, mais c'est nécessaire pour que le langage puisse écrire son propre runtime et des drivers. La stdlib native Rust couvre aujourd'hui ces cas — la question est de savoir si Axle veut rester autonome.

**Effort** : L · **Breaking** : non · **Priorité** : P3.

---

### L-05 — `sizeof` / `offsetof` seulement au voisinage de `extern "C"`

`ffi.md:283-300` : `offsetof(MSG, message)` et `sizeof<MSG>()` existent, mais dans le contexte des records `extern "C"`. Un `struct` Axle ordinaire n'a pas de `sizeof` accessible.

**Cible proposée.** `sizeof<T>()` et `offsetof<T>(field)` disponibles pour tout type à layout stable, en expression constante. C'est utile pour les buffers binaires, les sérialiseurs, et les assertions de layout.

**Effort** : S · **Breaking** : non.

---

## 7. La surface cible « v1 » — le contrat en une page

Si l'on applique les fiches ci-dessus, la surface tient dans ce contrat. C'est la cible à valider avant d'écrire du code.

### 7.1 Trois canaux de propriété, et un quatrième pour le partage

```axle
let x : T = v;              // binding immuable
let mut x : T = v;          // binding réassignable

fn f(borrow p : T)          // lecture, le caller garde (défaut, écrivable)
fn f(inout p : T)           // écriture visible chez le caller (ex-`mut`)
fn f(own p : T)             // consume, le caller perd (défaut pour un type possédé)
fn m(inout self)            // receiver mutable
fn m(own self)              // receiver consommé

T                            // type valeur / objet possédé
Shared<T>                    // handle compté, co-possédé
Weak<T>                      // observateur faible
```

Règles :

- `own` sur `Shared<T>` est une **erreur** (M‑03) ; la co-possession est le comportement du type.
- `inout` sur un type valeur est un vrai copy-in/copy-out (M‑01), donc visible.
- Le move d'un store s'écrit `move` (M‑07) ; sans `move`, un store copie ou refuse.

### 7.2 Un contrôle explicite du tier et de l'atomicité

```axle
let a = new Point(3, 4);             // inférence
let b = new stack Point(3, 4);       // vérifié : erreur si échappe
let c = new arena Point(3, 4);       // arène de la frame
let d = new heap Point(3, 4);        // heap possédé, jamais promu
arena { … }                          // portée de reset explicite

let l = Shared::local(Node());       // promesse vérifiée : jamais cross-thread
let m = Shared::atomic(Node());      // force l'atomicité
```

L'analyse d'échappement reste le défaut ; l'annotation est une **contrainte vérifiée**, pas un souhait (M‑13, X‑01).

### 7.4 Une égalité, un canal d'absence, un canal d'échec

```axle
if (a == b) { … }        // égalité structurelle, même type, aucune conversion
if (a is b) { … }        // identité référentielle
let x = xs.get(10);      // absence : T | null
let y = read(p);         // échec : T ! IOException
panic("bug");            // bug : Never, abort
```

Plus de `===`, plus de `@derive(Eq)` + `.equals` comme point d'entrée, plus de conversion dans `==` (S‑01, S‑02, S‑18, M‑18).

### 7.5 Un seul nettoyage à quatre portées, une seule règle d'ordre

```axle
let f = open(p);
defer f.close();         // sortie du bloc
drop buf;                // maintenant
try { … } finally { … }  // sortie du try
try (r : T = init) { … } // Closeable
arena { … }              // sortie de l'arène
```

Ordre : **LIFO sur tous les enregistrements de la portée**. Une page, un tableau, pas quatre paragraphes dispersés (X‑03).

### 7.6 Une grammaire d'annotation

```axle
@derive(Eq, Ord, ToString)     // positionnel (ensemble)
@vectorize(width: 4)           // nommé `key: value`
@link(symbol: "write")         // nommé `key: value`
@align(32)                     // nommé, entier
@layout(packed)                // nommé, mot
```

### 7.7 Un `if` expression, des labels, une itération uniforme

```axle
let level = if (lum > 0.5) { 7 } else { 3 };
outer: for (r of rows) { for (c of r.cells) { if (… ) { break outer; } } }
for (c of s) { … }             // char
for (i of r) { … }             // range stocké
```

### 7.8 La déclaration

```axle
pub static MAX : i32 = 2 * 8;      // un évaluateur constant
enum Level(i8) : Area { … }        // backing dans le nom, `:` = supertypes
exception NotFound : AppError { … }
type UserId = i64;                 // alias transparent (ou `newtype` pour le nominal)
```

---

## 8. Feuille de route

Trois phases, comme le PDF, mais avec les constats `M`/`X` en tête parce qu'ils sont les seuls qui touchent la correction.

### Phase 0 — corrections de surface sans rupture (1 à 2 semaines)

- **X-05** : inscrire l'hypothèse latente (globals constants aujourd'hui) dans `reference.md` ; aucune correction d'analyse tant qu'aucun global mutable n'existe.
- **M-20** : documenter le modèle de capacité dans `tour.md` et `declarations.md` (`let mut` pour la réassignation et l'écriture directe ; `mut self` pour une mutation déclarée), et retirer la phrase « the only spelling that allows writes ».
- **S-22** : commencer le catalogue de codes (les huit E0001 → codes dédiés).
- **M-18** : ajouter `panic : Never` (additif).
- **S-13** : ajouter les labels de boucle (additif).
- **S-21** : accepter `key: value` pour `@link` (additif).

### Phase 1 — la série 0.x (additif, non cassant)

- **M-13** : `new stack|arena|heap T(…)`, `arena { }`.
- **M-07** : accepter `move`, avertir sur les moves implicites.
- **S-11** : `if` expression.
- **S-12** : itération uniforme (string, range stocké, itérateur).
- **S-16** : ADT récursifs (boxage automatique).
- **S-17** : `@derive` sur struct/enum/générique.
- **S-19** : handler de `catch` en bloc-expression.
- **S-25 / S-26** : nettoyer `print`/`length`/`size`.
- **M-17** : captures de lambda par étapes.

### Phase 2 — v1.0 (cassant, à arbitrer)

- **M-01** : `mut`/`inout` uniforme sur les types valeur.
- `own` interdit sur `Shared` (suivi au ledger, `§484`).
- **S-01 / S-02** : égalité unique, `==` sans conversion, `is`.
- **S-03** : IEEE pour les flottants.
- **S-04** : une seule forme de parenthèses (le `for` C-style est conservé : décidé).
- **S-05** : `->` pour le retour, un espacement.
- **S-07** : backing d'enum dans le nom.
- **S-08** : `throw new` accepté.
- **S-09** : visibilité par défaut privée partout.
- **S-15** : labels réordonnables + défauts de paramètres.
- **S-23** : retrait des orthographes courtes de modules.
- **S-24** : alias transparent ou `newtype`.
- **S-30** : `Thread` dans le prelude.
- **M-15** : getter qui fuit → erreur.

> **Note de calendrier.** Le PDF propose la fenêtre v1.0 comme « le seul moment où ces ruptures sont gratuites ». Il a raison : chaque cycle de plus ajoute des utilisateurs à migrer. Les ruptures `S` (surface) devraient toutes entrer dans la même version majeure, sinon on paie N migrations.

---

## 9. Ce qu'il ne faut PAS changer

Les fondations sont bonnes et les propositions ci-dessus ne les touchent pas :

- **`match` exhaustif** avec or-patterns et gardes — la meilleure partie du langage.
- **`T | null` opt-in** avec narrowing de flux et `?.` / `??` — le bon compromis entre nullabilité et sûreté.
- **`! E` dans le type de retour** — l'échec visible, sans `throws` séparé ; le `!` comme « ou » est lisible.
- **`T | null` vs `T ! E`** — deux absences distinctes, bonne décision.
- **`::` vs `.`** — statique vs instance, jamais ambigu.
- **Pas de GC, pas d'annotations de lifetime** — l'objectif du langage.
- **`defer`** — le bon outil pour le nettoyage de bloc.
- **`| null` plutôt que `T?`** — cohérent avec `!`.
- **Les quatre tiers** — le modèle est bon ; c'est le contrôle qui manque, pas les tiers.
- **`@derive`, `@vectorize`, `@unroll`, `@float`, `@heat`, `@inline`, `@layout`** — la famille est cohérente, seule la grammaire d'arguments doit s'unifier.

---

## 10. Annexe — preuves et vérifications

### Vérifié dans le dépôt

| Fait | Fichier:ligne |
|---|---|
| `own` n'est consommé que comme préfixe de paramètre | `crates/1-frontend/axle_parser/src/declarations/functions.rs:256-260` |
| Parenthèses optionnelles `if` / `while` / `match` / `for` | `statements/if_stmt.rs:15` ; `statements/loops.rs:34,249-250,276-277` ; `statements/match_stmt.rs:25` |
| `for` C-style parsé | `statements/loops.rs:124` |
| `mut` sur paramètre = « may write » | `.claude/docs/memory/ownership/keywords.md:24` ; `.claude/docs/language/declarations.md:226` |
| `mut self` visible sur struct, `mut` param copié | `.claude/docs/language/classes-and-structs.md:143-149,240-248` |
| `own` sur `Shared` = `Keep::Retained` | `.claude/docs/memory/tiers/shared-refcount.md:42` |
| Tier choisi par analyse, jamais forcé | `.claude/docs/memory/tiers/overview.md:33-65` ; `.claude/docs/memory/ownership/escape-analysis.md:16-71` |
| `Borrows`/`Consumes` par site d'appel | `.claude/docs/memory/tiers/shared-refcount.md:126-135` |
| Atomicité par classe, seeds `spawn`/FFI, pas les globals | `.claude/docs/memory/tiers/shared-refcount.md:166-174` ; `docs/src/memory/shared.md:745-750` |
| Fuite du getter documentée | `.claude/docs/memory/philosophy.md:95-109` |
| Alias mutable non rejeté | `.claude/docs/memory/philosophy.md:82-90,162-167` |
| Aborts non rattrapables | `docs/src/errors/error-handling.md:196-211` |
| `panicMsg : void`, pas de `Never` | `docs/src/errors/error-handling.md:593-616` |
| Captures de lambda limitées | `docs/src/language/tour.md:992-1012` |
| `@derive` classe seulement | `docs/src/vectorisation/annotations.md` (tableau des annotations) ; `tour.md:1450-1453` |
| Payload d'enum porteur refusé | `.claude/docs/language/enums-and-matching.md:63-76` |
| Pas d'alias transparent | `.claude/docs/language/types.md:276-286` |
| Champs alignés 16 max, `@layout(packed)` | `.claude/docs/memory/tiers/overview.md:73-109` ; `annotations.md` |
| `sizeof`/`offsetof` exigent un layout promis (`extern "C"`) | `docs/src/interop/ffi.md:283-300` ; exécution z1/z2 |
| `synchronized` sur identité d'objet | `docs/src/language/conventions.md:299-354` |

### 10.2 Vérifié à l'exécution (binaire `target/debug/axle` 0.19.0-dev, f46f889)

| Sonde | Programme | Résultat mesuré | Fiche |
|---|---|---|---|
| t3 | `shiftParam(mut p : Point)`, `r.bump()`, `shiftClass(mut b : Box)` | `p.x=1` (copie), `r.x=2` (visible), `c.x=11` (visible) | M-01 |
| t4 | `let b = new Box(1); b.bump();` (+ struct) | compile, s'exécute, exit 4 (les deux mutations ont eu lieu) | M-20 |
| t5 | `let b = new Box(1); b.x = 99;` | E0004 | M-20 |
| gl1 | `static G : Shared<C> = share new C()` | E0720 — aucun global mutable, donc X‑05 latent | X-05 |
| d1 | champ de struct lu depuis une autre classe | compile | S-09 |
| d2 | `enum Expr { Add(Expr, Expr) }` | E0001 | S-16 |
| d3 | `@derive(Eq)` sur `struct` | E0012 | S-17 |
| d4 | getter `return self.buf` | compile, s'exécute | M-15 |
| d5 | `type UserId = i64; let n : i64 = u;` | E0001 (type distinct) | S-24 |
| e1-e3 | `==` struct / `==` classe / `===` string | E0761 / adresses / contenu | S-01 |
| v1/v2 | store `h.w = mine` (buffer) / `h.s = mine` (string) | E0501 / compile et s'exécute | M-07 |
| v3 | défaut de **classe** `cap : i32 = 2 * 8` | compile | S-10 |
| v4 | `@derive(Eq)` sur une classe générique | PARSE « not supported … yet » | S-17 |
| c1/c2 | `for (c of s)` / `for (i of r)`, `r` variable | E0517 / E0517 | S-12 |
| z3/z4 | `for (x of it)` avec `hasNext`/`next`, avec et sans `: Iterator<i32>` | compile et s'exécute (exit 0) | S-12 |
| c3/c3b | `for (let i = 0; …)` / `let mut i; for (i = 0; …)` | E0004 (init immuable) / compile et s'exécute | S-04 |
| fmt1/fmt2 | `axle fmt` sur `if cond` / `for i of` | réécrit en `if (cond)` / `for (i of)` | S-04 |
| c4/c5/c6 | `if cond` sans parenthèses / `i64 == i32` / `string ==` | compile / compile (`==` convertit) / contenu | S-04, S-02 |
| g1 | `fn f() -> i32` | PARSE | S-05 |
| g2/g3 | argument nommé réordonné / paramètre par défaut | E0745 / PARSE | S-15 |
| g4/g5 | lambda capturant un `struct` / `self` | E0731 / E0700 | M-17 |
| g6 | `use std::math;` | compile (orthographe courte) | S-23 |
| h2 | `catch e { println(…); }` sans valeur | E0001 | S-19 |
| h3 | `print`, `println`, `a.length` | compile et s'exécute | S-25, S-26 |
| h4 | `await t;` sur `Future<i32>` | compile (résultat jeté) | A-03 |
| h5/h6 | `n.checkedAdd(1)` / `n.wrappingAdd(3)` | E0015 (inexistant) | L-03 |
| i1 | `@link(symbol: "write")` | PARSE | S-21 |
| i2 | `@align(32)` | E0011 | L-01 |
| j1 | `spawn` + `Shared` | IR : 4 `atomicrmw` + 3 fences | X-01 |
| i4 | `Shared` local, pas de spawn | IR : 0 `atomicrmw` | X-01 |
| k1-k3 | `s.length`, `t.timeout(ms)`, `await t.timeout(ms)` | compile / compile / E0001 + E0728 | S-26, A-04 |
| k5 | `@layout(packed)` + `sizeof<H>()` | compile, exit 0 | L-02, L-05 |
| r1 | `1.0 / x` avec `x = 0.0` | abort « float division: divisor is zero », exit 1 | S-03 |
| r2 | `enum Level : i8, Area` | parse, E0026 (méthode manquante) — la liste mélange backing et trait | S-07 |
| r3 | `throw new NF("x")` | E0001 « redundant `new` in throw position » | S-08 |
| r4/r5 | `const MAX = 2 * 8` / défaut de struct `= 2 * 8` | E0720 / compile | S-10 |
| r6 | `xs[i]!` | PARSE (pas d'opt-out de borne) | L-03 |
| r7 | `asm!` | PARSE (inexistant) | L-04 |
| r8 | `outer: for … break outer;` | PARSE | S-13 |
| f1 | `let x = if …` | PARSE | S-11 |
| f2 | `` `hi ${n}` `` | compile, imprime `hi 42` | S-14 |
| f3/f4 | `Future` / `Thread` sans import | compile / E0002 | S-30 |
| y1/y2 | `Thread::run` + `join` / `Thread::create` + `run` + `join` | compilent et s'exécutent avec `! IllegalStateException` ; E0005 sans | A-02 |

### 10.3 Ce qui reste `Doc` (lu, non rejoué)

| Fait | Pourquoi non rejoué |
|---|---|
| Le getter `return self.buf` **fuit** effectivement (M-15) | il compile (d4) ; mesurer la fuite demande un profileur/ASAN, non disponible ici |
| `Borrows`/`Consumes` change les inc/dec émis (M-16) | l'analyse est lue dans le code (`param_rc_convention.rs`) ; la variation IR selon les call sites n'a pas été mesurée |
| `refcount_pair_is_net_zero` (X-06) | comportement lu dans `shared-refcount.md` ; aucun compteur d'ops IR mesuré |
| `char` UTF-32 / coût O(n) de `charAt` (S-27) | lecture de `types.md:129,187` ; pas de mesure |
| `@derive` sur classe générique (S-17) | `tour.md:1451` ; non rejoué |
| L'alignement effectif d'une allocation `Shared` (L-01) | constantes lues (`MAX_CLAIMABLE_ALIGN = 16`) ; pas d'observation binaire |

### 10.4 Ce que le PDF ne couvre pas et que cette revue ajoute

1. **`mut` sur struct param copie** (M‑01) : le PDF dit « mut a trois contrats » sans voir que l'un d'eux ne fait rien.
2. **Le move type-dirigé au store** (M‑07) : absent du PDF, et c'est la source d'UAF la plus documentée du dépôt.
3. **Le tier non forçable** (M‑13) : absent du PDF, c'est la perte de contrôle bas niveau principale.
4. **L'inférence `Borrows`/`Consumes`** (M‑16) : absent, c'est le déterminisme de perf.
5. **L'analyse d'atomicité aveugle aux globals** (X‑05) : absent du PDF ; requalifié en hypothèse latente après vérification (aucun global mutable n'existe).
6. **`let` contourné par `mut self`** (M‑20) : le comportement est le modèle de capacité (la méthode porte la permission) ; c'est la phrase du tour « the only spelling that allows writes » qui est fausse.

### Points laissés ouverts (à trancher par l'auteur du langage)

- `mut` reste-t-il le mot du paramètre (option M‑01 recommandée), ou devient-il `inout` (plus propre, plus cassant) ?
- Le move explicite (`move`) est-il un objectif v1, ou une dépréciation progressive ?
- `Mutex<T>` (A‑05) : le langage doit-il posséder le verrou, ou rester sur `synchronized` + convention ?
- `asm!` / volatile (L‑04) : Axle veut-il écrire son runtime en Axle un jour ? Si non, ces portes sont inutiles.

---

## 11. Conclusion

La surface d'Axle n'a pas un problème de fonctionnalités manquantes : elle a un problème de **contrats implicites**. Les trois questions qui reviennent dans chaque fiche sont toujours les mêmes :

1. **Qui possède cette valeur ?** — aujourd'hui, la réponse dépend du type (`Shared`, `string`, buffer), du site (`store` vs appel), et d'une analyse globale (`Borrows`, tier). Elle doit être lisible sur la ligne : un mot par contrat (M‑01…M‑07).
2. **Où cette valeur vit-elle ?** — aujourd'hui, la réponse est une analyse d'échappement non forçable, non auditables à la lecture. Elle doit être « inférée par défaut, forçable et vérifiée » (M‑13, X‑01).
3. **Que se passe-t-il si ça échoue ?** — aujourd'hui, quatre canaux pour les bornes, deux pour l'absence, trois pour l'abort. Elle doit être « une intention, un canal » (S‑18, S‑01, M‑18).

Les 26 constats du PDF sont réels et méritent la feuille de route qu'il propose. Cette revue ajoute la couche qui manquait : le **noyau mémoire**, les **analyses globales**, et les **syntaxes mortes** — c'est-à-dire les endroits où la propreté de la surface ne suffira pas, parce que le problème est derrière la ligne, dans ce que le compilateur infère sans le dire.

Le critère de réussite est simple : une ligne d'Axle doit pouvoir être expliquée à un développeur venu de TypeScript **sans ouvrir la documentation**, et un fichier `.axle` doit produire le même binaire et les mêmes performances quels que soient les autres fichiers du projet. Aujourd'hui, ni l'un ni l'autre n'est vrai.



