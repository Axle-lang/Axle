# Discipline des blocs `unsafe` — `codegen`

> **Date** : 19 juin 2026
> **Thématique** : couverture des commentaires `// SAFETY:` sur les blocs `unsafe` du compilateur (côté codegen).
> **Sévérité** : robustesse + maintenabilité — basse (peu de sites), mais **signal de rigueur** important pour un projet public.
> **Risque de régression** : nul (ajout de commentaires / micro-refactor).

---

## 1. Volumétrie & localisation

**Mesures** (codegen, hors tests) :
- **19** blocs/usages `unsafe`.
- **16** commentaires `SAFETY` présents.
- **1** `#[allow(unused_unsafe)]` (`binary/lib_lookup.rs:135`).

Répartition des `unsafe` :

| Fichier | Sites | Nature probable |
|---------|-------|-----------------|
| `binary/lib_lookup.rs` | 4 | chargement de bibliothèques (dlopen-like / FFI plateforme) |
| `hir_codegen/mem/malloc_array.rs` | 2 | calcul de layout d'allocation |
| `hir_codegen/builtins/strings.rs` | 2 | manipulation de buffers string |
| `post_link.rs` | 1 | post-traitement binaire |
| `hir_codegen/mem/index/gep.rs` | 1 | GEP / arithmétique de pointeur |
| `hir_codegen/loops/{range,idiom}.rs` | 2 | — |
| `optimization/metadata/{invariant,distinct}_md.rs` | 2 | API inkwell/LLVM bas niveau |
| `expr/leaves/string_literal.rs` | 1 | littéral string |

---

## 2. Le constat : `19 unsafe` vs `16 SAFETY`

L'écart (**≈ 3 blocs `unsafe` sans commentaire `SAFETY` adjacent**) est un défaut de **rigueur documentaire**, pas nécessairement un bug. Mais :

- Le pipeline doc revendique que **côté runtime**, « every `unsafe` block carries an explicit `// SAFETY:` comment ». Cette discipline **n'est pas** étendue à codegen — alors que codegen fait aussi de l'`unsafe` (FFI plateforme, GEP, layout). Pour un projet « sérieux/prod », la même règle devrait s'appliquer aux deux couches.
- Un `unsafe` **sans** `SAFETY:` est un endroit où l'invariant relié (alignement, non-nullité, durée de vie du pointeur, taille) n'est **pas écrit** — donc invérifiable par un reviewer et fragile à la refonte.

> **Note méthodo** : le décompte `19 vs 16` est approximatif (un `SAFETY` peut couvrir plusieurs lignes, ou être à distance). L'action n'est pas « il manque exactement 3 commentaires » mais « auditer les 19 sites et garantir un `SAFETY:` par bloc ».

---

## 3. Le `#[allow(unused_unsafe)]` — signal à traiter

**`binary/lib_lookup.rs:135`** : `unused_unsafe` = le bloc `unsafe { … }` ne contient **plus** d'opération unsafe (résidu de refactor), OU il est unsafe seulement sur **certaines** plateformes (compilation conditionnelle).

Deux issues :
1. **Bloc vraiment vide d'unsafe** ⇒ retirer le `unsafe` (et l'`#[allow]`). Un `unsafe` superflu dilue le signal.
2. **Unsafe conditionnel par plateforme** ⇒ documenter (`// SAFETY (windows): …`) et expliquer pourquoi l'autre plateforme le voit comme `unused`. Idéalement, restructurer pour que l'`unsafe` n'existe que dans la branche `#[cfg]` qui en a besoin, supprimant le `unused_unsafe`.

---

## 4. Proposition : étendre la discipline `SAFETY` à codegen (watchdog)

Le projet a déjà une famille de watchdogs `tools/check_*.sh`. Ajouter (ou étendre un existant) :

```
check_safety_comment_on_unsafe.sh  —  tout bloc `unsafe {` en production
                                       (sema + codegen) doit avoir un
                                       `// SAFETY:` dans les N lignes au-dessus.
```

C'est **exactement** dans l'esprit des watchdogs existants (`check_no_unwrap`, `check_no_panic_family`) : transformer une discipline en règle CI. Effet : impossible d'ajouter un `unsafe` non documenté.

> Précaution : réutiliser `tools/lib/test_boundary.sh` pour ne scanner que la production (les tests peuvent avoir des `unsafe` de fixture).

---

## 5. Revue ciblée des sites à plus fort risque

Par ordre de criticité mémoire, à relire en priorité :

1. **`mem/index/gep.rs`** (GEP) — l'arithmétique de pointeur est la source n°1 d'UB. Le `SAFETY:` doit documenter : index dans les bornes (garanti par le `bounds-check` sema ou par construction), pointeur non-null, type d'élément correct.
2. **`mem/malloc_array.rs`** (layout) — le calcul de taille doit être overflow-checked (le pipeline doc revendique `checked_add(HEADER_SIZE, user_size)` côté runtime ; vérifier que le **calcul de layout côté codegen** ne fait pas un `as`/`*` non vérifié).
3. **`builtins/strings.rs`** — buffers string : non-null, longueur cohérente, encodage.
4. **`binary/lib_lookup.rs`** — FFI plateforme : durée de vie du handle de lib, symboles résolus non-null.

Pour chacun, le `SAFETY:` doit nommer **quel invariant amont** garantit la sûreté (souvent : un check sema, une constante de `limits`, ou une post-condition runtime).

---

## 6. Synthèse

| # | Constat | Action | Priorité |
|---|---------|--------|----------|
| 1 | ~3 `unsafe` sans `SAFETY:` | compléter les commentaires | moyenne |
| 2 | discipline `SAFETY` non étendue à codegen | watchdog `check_safety_comment_on_unsafe.sh` | moyenne |
| 3 | `#[allow(unused_unsafe)]` lib_lookup | retirer le `unsafe` superflu ou documenter le `#[cfg]` | basse |
| 4 | sites GEP / malloc_array à risque | revue prioritaire + `SAFETY` nommant l'invariant amont | **haute** |

**Cœur** : étendre à codegen la règle « un `unsafe` = un `SAFETY:` » déjà appliquée au runtime, via un watchdog. Faible coût, fort signal de rigueur, et force à écrire les invariants de pointeur là où les bugs mémoire naissent (GEP, layout).
