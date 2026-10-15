# 05 — Incohérences entre les documents et le code

Chaque entrée est **vérifiée dans les sources du compilateur** ou dans la page,
pas lue dans la prose. Une ligne de doc fausse coûte à **chaque** lecteur une
conclusion fausse tenue avec confiance, alors que la ligne d'origine est
gratuite à corriger.

Convention de notation : **[D]** = la doc ment, le code a raison · **[C]** = le
code a tort · **[D/C]** = les deux documents se contredisent sans qu'on sache
lequel a raison.

*Ce fichier listait une quinzaine d'entrées à la rédaction. La plupart ont été
corrigées depuis (les « default args » de `declarations.md`, le float→int par
`as` de `types.md`, la phrase « confined and grep-exhaustive » de
`interop-and-crates.md`, `println(bool)`, la fuite inventée du `toString()`, la
section « Scope quirk » de `error-handling.md`, le `set` de `collections.md`,
la contradiction de greffage `oop.md` vs `stdlib/lang.md`, `volatile`). Ne
restent que celles encore ouvertes.*

---

## 1. [D] La table du modèle d'erreur montre encore `expr?`

`docs/src/errors/error-handling.md:21`, dans la table « Three spellings cover
the whole surface » :

```
| `expr?` | propagate `expr`'s failure to the enclosing `!` set |
```

**Ce qui est vrai.** Le postfixe `?` de propagation a été **retiré** : c'est une
erreur de parse nommée. La **même page** le dit vingt lignes plus bas
(`error-handling.md:340` : *« A postfix `?` is **refused** (a parse error, with
a named message) »*), et le CHANGELOG porte l'entrée **Breaking** (« A postfix
`?` no longer propagates a failure… Migration: delete it »). La table est un
**résidu** : la page se contredit elle-même.

**Correctif :** retirer la ligne `expr?` de la table — il ne reste que le `!` de
la signature et le `catch`.

---

## 2. [D] « la conformance vérifie l'ensemble de méthodes requis » pour les traits réservés

`.claude/docs/stdlib/collections.md`, section « Reserved traits » :

> *« `trait Iterator<T>`, `trait Collection<T>`, `trait List<T>`, `trait Map<K,
> V>`, `trait Set<T>` — named contracts a class opts into with `: Trait`, where
> the conformance check enforces the required method set. »*

**Ce qui est vrai.** `[§116]` le dit explicitement : c'est vrai d'un trait non
générique (`Closeable`) et **non vérifié pour un trait générique** — parce que
`HirTypeDef::Trait` ne porte pas d'arguments de type, donc `class C :
Iterator<i32>` perd le `i32` et la conformance compare un `TypeParam(0)` non
substitué. Aucun trait de cette liste n'a d'implémenteur dans tout le stdlib.

**Correctif :** dire « non vérifié pour un trait générique » dans la page.

---

## 3. [D] Un exemple du tour réassigne un `let` immuable

`docs/src/language/conventions.md` : le bloc « Envelopper une ressource » écrit

```axle
let b : i32 = input.read();
while (b >= 0) {
    output.write(b);
    b = input.read();          // E0004 depuis la 0.17
}
```

`b` est réassigné alors que le binding est immuable (**E0004**). C'est un
**résidu de migration** : les autres exemples de ce fichier (la section « Test
programs ») et ceux de `tour.md` / `hello.md` ont été corrigés en `let mut`,
mais pas celui-ci.

**Correctif :** `let mut b : i32 = input.read();`.

---

## 4. [D] `smalt/LIMITATIONS.md` et le README de smalt sont en retard

Ce n'est pas dans le dépôt du compilateur, mais c'est la documentation
d'utilisateur la plus utile qui existe pour ce langage, et elle est en retard de
trois versions :

| Entrée | Ce qu'elle dit | État réel |
|---|---|---|
| LIMITATIONS §2.7 | `@derive(Eq) struct P` compiled | refusé, **E0012** |
| LIMITATIONS §2.8 | un `Task<T>` dans un champ, joint par `.join()` | `Task<T>` **n'existe plus** (0.16) : `Future<T>` + `await` |
| README, quick-start | `let running = true; … running = false;` | **E0004** depuis 0.17 |
| README, prérequis | « Axle 0.14.0+ » | 0.17.0 aujourd'hui |

Ce n'est pas une faute de smalt — c'est la **conséquence** de la rupture décrite
en [`04`](LANGUAGE_REVIEW_04_VERBOSITE_2026-10-14.md#la-casse-des-renommages). Mais l'effet
est mesurable : la bibliothèque vitrine du langage, celle qu'un nouveau venu
clone en premier, **ne compile pas sur `main`**, et sa page de limitations
enseigne une API qui n'existe plus.

---

## 5. [C] Les mots réservés ne sont réservés que pour les autres

`crates/1-frontend/axle_lexer/src/keywords.rs` liste une liste **plate** de mots
réservés — vérifié, elle contient `type`, `malloc`, `free`, `of`, `drop`,
`super`. Conséquence : `BytePool::free()`, `BitmapFont::of(face)` et tout champ
nommé `type` sont impossibles, et le diagnostic pointe le nom sans dire qu'il est
pris (smalt a dû renommer en `spare()` et `baked()`, LIMITATIONS §2.3).

`of` n'est un mot-clé **que** dans `for (x of xs)` ; `malloc`/`free` ne sont
même pas des mots-clés du langage mais des **builtins**. Réserver un nom
partout parce qu'il est significatif dans un contexte est une économie de
parseur payée par l'utilisateur.

**Correctif :** rendre ces mots contextuels.

---

## Note — la leçon `@derive` (à garder pour la méthode, pas comme un correctif)

À la rédaction, cette revue avait repris — et corrigé — un constat qui circulait :
`@derive(Eq)` sur un `struct` *accepté et silencieusement ignoré*. **C'était
faux.** Le compilateur le refuse (`E0012: @derive does not apply to a struct`,
idem `enum`, `fn`), proprement, à la ligne du `@derive`.

Le piège vaut d'être retenu : trois sources indépendantes (le parser, qui laisse
bien tomber l'annotation à `derive/mod.rs` ; le corpus `LIMITATIONS.md` ; une
seconde revue) disaient la même chose fausse, et **aucune n'était le
compilateur**. C'est précisément le mode d'échec que ce fichier existe pour
attraper. La règle qui en sort : une source qui n'est pas le compilateur, même
multipliée par deux, ne le remplace pas — et `[D]`/`[C]` doivent être tranchés en
lisant le code ou en lançant le binaire, jamais la prose.

---

## Récapitulatif

| # | Type | Fichier | Correctif | Coût |
|---|---|---|---|---|
| 1 | doc auto-contredite | `docs/src/errors/error-handling.md:21` | retirer la ligne `expr?` de la table | 1 ligne |
| 2 | doc fausse | `.claude/docs/stdlib/collections.md` (Reserved traits) | « non vérifié pour un trait générique » | 1 phrase |
| 3 | doc périmée | `docs/src/language/conventions.md` | `let mut b` sur l'exemple d'`input.read()` | 1 mot |
| 4 | doc périmée | `tests/programs/smalt/{LIMITATIONS,README}.md` | `@derive`, `Task<T>`/`.join()`, `let mut`, version | submodule |
| 5 | ergonomie | `crates/1-frontend/axle_lexer/src/keywords.rs` | rendre `of` / `malloc` / `free` contextuels | parseur |

Les entrées **1 à 4** coûtent moins d'une heure au total et retirent quatre
conclusions fausses de la documentation d'un langage qui se définit par sa
documentation.
