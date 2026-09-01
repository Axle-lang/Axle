# Discipline des blocs `unsafe` — `codegen`

> **Campagne** : 19 juin 2026. **Reste ouvert vérifié contre l'arbre le 9 août 2026.**
> **Sévérité** : robustesse + signal de rigueur — basse.

Le contexte a bougé dans le bon sens depuis la campagne : le kernel codegen est
`#![deny(unsafe_code)]` (`axle_codegen_kernel/src/lib.rs:74`) et confine ses
échappées à trois modules `#[allow(unsafe_code)]` de production — `builder/gep.rs:23`,
`builder/flags.rs:26`, `metadata/distinct.rs:26` — chacun pour une opération dont
LLVM n'offre pas de voie sûre, énumérées en tête de crate (`lib.rs:63`).

**L'écart de commentaires est fermé** : tout bloc `unsafe` de production dans
`crates/3-codegen` porte un `// SAFETY:`. Ce qui reste est la règle elle-même —
« un `unsafe` = un `// SAFETY:` » n'est tenue que par la discipline, aucun gate
ne la garde (§1).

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

Un commentaire qui dit « c'est sûr » sans dire **pourquoi** ne vaut rien. Trois
des quatre sites que ce rapport visait nomment désormais leur invariant amont :

- **`mem/index/gep.rs:317-322`** — nomme ce qui borne l'index (`emit_bounds_trap`
  pour `Checked`, `static_array_len` / `static_buf_count` pour `Elided`), la
  précondition inbounds, et le fait que les constructeurs GEP d'inkwell sont
  `unsafe` en tant que frontière d'API seulement. `Addressing::Hint` est
  délibérément routé hors du chemin `unsafe` (`:325-328`).
- **`builtins/strings.rs:42-47,92-96`** — nomme la dette du caller
  (`i < length(s)`, puis la plus large `off + 8 <= __string_byte_len(s)`) et la
  NUL-terminaison garantie par le runtime.
- **`mem/malloc_array.rs:334-340,366-372`** — nomme l'étendue de l'allocation et
  l'obligation inbounds du `byte_gep`. **Reste ouvert** : aucun des deux ne nomme
  la constante de `axle_common::limits` qui rend le produit `count × sizeof` non
  débordant — la question de l'overflow n'est effleurée qu'en passant (`:125`).

`binary/lib_lookup.rs` n'appartient pas à cette liste : le fichier ne contient
aucun `unsafe` de handle de bibliothèque. Ses trois blocs (`:136,144,175`) sont
des appels `std::env` dans son `#[cfg(test)] mod tests` (ouvert `:122-123`).

## 3. Le `#[allow(unused_unsafe)]` de `binary/lib_lookup.rs`

Seul du dépôt, à `lib_lookup.rs:135`. Il n'est ni un résidu de refactor ni une
conditionnelle de plateforme : il est **conditionnel à l'édition**, et il est
dans du code de test. `std::env::set_var` est `unsafe` en Rust 2024 et ne l'est
pas avant ; le motif est écrit sur place (`:133-134`). Il n'y a donc pas de
branche `#[cfg]` où pousser le `unsafe`, et la restructuration que ce rapport
proposait ne s'applique pas.
