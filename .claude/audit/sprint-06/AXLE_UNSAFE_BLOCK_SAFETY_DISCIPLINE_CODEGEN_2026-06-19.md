# Discipline des blocs `unsafe` — `codegen`

> **Campagne** : 19 juin 2026. **Reste ouvert vérifié contre l'arbre le 9 août 2026.**
> **Sévérité** : robustesse + signal de rigueur — basse.

Le contexte a bougé dans le bon sens depuis la campagne : le kernel codegen est
`#![deny(unsafe_code)]` et confine ses constructeurs de GEP à un unique module
`#[allow(unsafe_code)]` audité. Le constat de fond, lui, tient : la règle « un
`unsafe` = un `// SAFETY:` » que le runtime s'applique n'est **pas** étendue à
codegen, et l'écart y est toujours mesurable (une vingtaine de blocs, quelques-uns
sans commentaire adjacent).

---

## 1. Aucun watchdog ne garde la règle

`tools/watchdogs/` a `check_no_raw_ptr_outside_unsafe.sh` (côté stdlib `.axle`), mais
rien qui exige un `// SAFETY:` au-dessus d'un `unsafe {` en production Rust. Tant que
la règle n'est qu'une habitude, l'écart se recreuse à chaque ajout — c'est exactement
ce que les watchdogs existants (`check_no_unwrap`, `check_no_panic_family`) évitent
pour leurs propres règles.

Le gate est simple à écrire et doit rider `tools/watchdogs/lib/scan.sh` pour ne
scanner que la production. Et comme tout gate du dépôt, il ne compte que s'il arrive
avec sa fixture rejetée **et** sa fixture acceptée dans `test_watchdogs.sh` : un gate
`SAFETY` qui ne trouve rien parce qu'il cherche mal est précisément le cas que la
doctrine du dépôt décrit.

## 2. Les sites où le `SAFETY:` doit nommer l'invariant amont

Par ordre de conséquence, un commentaire qui dit « c'est sûr » sans dire **pourquoi**
ne vaut rien :

- **`mem/index/gep.rs`** — l'arithmétique de pointeur. Le `SAFETY:` doit nommer ce qui
  borne l'index (le bounds-check sema, ou la construction qui le rend inatteignable),
  la non-nullité, et le type d'élément.
- **`mem/malloc_array.rs`** — le calcul de layout : quelle constante de
  `axle_common::limits` rend le produit `count × sizeof` non débordant. Le ledger
  porte d'ailleurs un landmine ouvert sur ce multiply pour les counts dynamiques.
- **`builtins/strings.rs`** — non-nullité, longueur, encodage du buffer.
- **`binary/lib_lookup.rs`** — durée de vie du handle de bibliothèque et des symboles
  résolus.

## 3. Le `#[allow(unused_unsafe)]` de `binary/lib_lookup.rs`

Toujours en place. `unused_unsafe` dit une de deux choses : soit le bloc n'a plus rien
d'unsafe (résidu de refactor — retirer le `unsafe` et l'`allow`, un `unsafe` superflu
dilue le signal), soit il n'est unsafe que sur une plateforme, auquel cas la
restructuration qui met le `unsafe` **dans** la branche `#[cfg]` qui en a besoin fait
disparaître l'`allow` au lieu de le documenter.
